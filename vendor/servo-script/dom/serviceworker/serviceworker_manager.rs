/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Runs the service workers of an origin.
//!
//! The network keeps the registrations. The constellation starts a manager when one of them has
//! something to do, and ends it soon after its last worker has ended.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, Sender, unbounded};
use fonts::{FontContext, SystemFontServiceProxy};
use net_traits::CoreResourceMsg;
use net_traits::service_worker::{
    WorkerEntry, WorkerFetch, WorkerRegistration, WorkerRegistryMsg,
};
use servo_base::generic_channel::{self, GenericCallback, GenericSend, GenericSender, RoutedReceiver};
use servo_base::id::{
    PipelineId, PipelineNamespace, ServiceWorkerId, ServiceWorkerRegistrationId, WorkerId,
};
use servo_constellation_traits::{
    Job, JobError, JobType, SWManagerSenders, ServiceWorkerClient, ServiceWorkerClientMsg,
    ServiceWorkerEvent, ServiceWorkerManagerFactory, ServiceWorkerManagerMsg, ServiceWorkerMsg,
    ServiceWorkerStart, ServiceWorkerState, WorkerGlobalScopeInit,
};
use servo_url::{ImmutableOrigin, ServoUrl};
use storage_traits::cache_storage::{CacheName, CacheOperation, CacheStorageThreadMessage};
use uuid::Uuid;

use crate::dom::abstractworker::MessageData;
use crate::dom::serviceworkerglobalscope::{
    ServiceWorkerControlMsg, ServiceWorkerGlobalScope, ServiceWorkerScriptMsg,
    ServiceWorkerStartInfo,
};
use crate::runtime::script_runtime::ThreadSafeJSContext;

/// A worker without work ends after this time.
const WORKER_REST: Duration = Duration::from_secs(30);
/// A worker that neither gets nor finishes work for so long hangs.
const WORKER_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// The manager without workers ends after this time.
const MANAGER_REST: Duration = Duration::from_secs(5);
/// A navigation looks for a new version of the worker, but the page comes first.
const UPDATE_DELAY: Duration = Duration::from_secs(3);
const UPDATE_INTERVAL: Duration = Duration::from_secs(60);

/// A worker with a thread.
struct Running {
    sender: Sender<ServiceWorkerScriptMsg>,
    control: Sender<ServiceWorkerControlMsg>,
    context: ThreadSafeJSContext,
    closing: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    script_url: ServoUrl,
    /// Whether its script ran.
    is_ready: bool,
    /// The events that it did not finish.
    pending: usize,
    /// When it got or finished something.
    last_use: Instant,
}

impl Running {
    /// <https://w3c.github.io/ServiceWorker/#terminate-service-worker>
    fn end(self) -> JoinHandle<()> {
        self.closing.store(true, Ordering::SeqCst);
        let _ = self.control.send(ServiceWorkerControlMsg::Exit);
        self.context.request_interrupt_callback();
        self.thread
    }
}

/// <https://w3c.github.io/ServiceWorker/#dfn-job>
struct Task {
    kind: JobType,
    scope: ServoUrl,
    script_url: ServoUrl,
    /// The promise that waits. `None` for an update that nobody asked for.
    answer: Option<(u64, GenericCallback<ServiceWorkerClientMsg>)>,
}

impl Task {
    fn finish(&mut self, result: Result<Option<Box<WorkerRegistration>>, JobError>) {
        if let Some((token, client)) = self.answer.take() {
            let _ = client.send(ServiceWorkerClientMsg::JobDone(token, result));
        }
    }
}

/// The new worker that the current job is about.
struct Installation {
    task: Task,
    registration: ServiceWorkerRegistrationId,
    worker: WorkerEntry,
}

/// The manager of the service workers of an origin.
pub struct ServiceWorkerManager {
    origin: ImmutableOrigin,
    own_sender: GenericSender<ServiceWorkerMsg>,
    constellation_sender: GenericSender<ServiceWorkerManagerMsg>,
    init: WorkerGlobalScopeInit,
    font_context: Arc<FontContext>,

    registrations: Vec<WorkerRegistration>,
    clients: HashMap<PipelineId, ServiceWorkerClient>,
    running: HashMap<ServiceWorkerId, Running>,
    /// The threads that end.
    ending: Vec<JoinHandle<()>>,

    /// <https://w3c.github.io/ServiceWorker/#dfn-job-queue>, one for all scopes.
    tasks: VecDeque<Task>,
    installation: Option<Installation>,
    /// <https://w3c.github.io/ServiceWorker/#dfn-skip-waiting-flag>
    skip_waiting: HashSet<ServiceWorkerId>,
    /// The requests for workers that are not activated yet.
    held_fetches: Vec<Box<WorkerFetch>>,

    checked: HashMap<ServoUrl, Instant>,
    check_at: HashMap<ServoUrl, Instant>,

    /// The number of messages from the constellation.
    received: u64,
    last_use: Instant,
    is_reported_idle: bool,
}

impl ServiceWorkerManagerFactory for ServiceWorkerManager {
    fn create(senders: SWManagerSenders, origin: ImmutableOrigin) -> JoinHandle<()> {
        thread::Builder::new()
            .name("SvcWorkerManager".to_owned())
            .spawn(move || {
                PipelineNamespace::set_installer_sender(senders.namespace_request_sender);
                PipelineNamespace::auto_install();
                let font_context = Arc::new(FontContext::new(
                    SystemFontServiceProxy::new(&senders.system_font_service_sender),
                    senders.paint_api,
                    senders.init.resource_threads.clone(),
                ));
                let mut manager = ServiceWorkerManager {
                    origin,
                    own_sender: senders.own_sender,
                    constellation_sender: senders.constellation_sender,
                    init: senders.init,
                    font_context,
                    registrations: vec![],
                    clients: senders
                        .clients
                        .into_iter()
                        .map(|client| (client.id, client))
                        .collect(),
                    running: HashMap::new(),
                    ending: vec![],
                    tasks: VecDeque::new(),
                    installation: None,
                    skip_waiting: HashSet::new(),
                    held_fetches: vec![],
                    checked: HashMap::new(),
                    check_at: HashMap::new(),
                    received: 0,
                    last_use: Instant::now(),
                    is_reported_idle: false,
                };
                manager.registrations = manager.known_registrations().unwrap_or_default();
                manager.run(senders.receiver.route_preserving_errors());
                manager.end();
            })
            .expect("Thread spawning failed")
    }
}

impl ServiceWorkerManager {
    fn run(&mut self, receiver: RoutedReceiver<ServiceWorkerMsg>) {
        loop {
            match receiver.recv_timeout(self.time_to_next_check()) {
                Ok(Ok(ServiceWorkerMsg::Exit)) => return,
                Ok(Ok(message)) => {
                    self.handle(message);
                    self.run_tasks();
                },
                Ok(Err(error)) => warn!("Wrong message for service workers: {error:?}"),
                Err(RecvTimeoutError::Timeout) => self.check(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn end(&mut self) {
        for (_, worker) in self.running.drain() {
            self.ending.push(worker.end());
        }
        for thread in self.ending.drain(..) {
            if thread.join().is_err() {
                warn!("A service worker panicked");
            }
        }
    }

    fn time_to_next_check(&self) -> Duration {
        let now = Instant::now();
        let workers = self.running.values().map(|worker| {
            let is_busy = worker.pending > 0 || !worker.is_ready;
            worker.last_use + if is_busy { WORKER_PATIENCE } else { WORKER_REST }
        });
        let rest = (self.running.is_empty() && !self.is_reported_idle)
            .then_some(self.last_use + MANAGER_REST);
        let ending = (!self.ending.is_empty()).then_some(now + Duration::from_secs(1));
        workers
            .chain(rest)
            .chain(ending)
            .chain(self.check_at.values().copied())
            .min()
            .map_or(WORKER_PATIENCE, |next| {
                next.saturating_duration_since(now)
                    .max(Duration::from_millis(10))
            })
    }

    /// Does what the time asks for. No message waits at this moment.
    fn check(&mut self) {
        let now = Instant::now();
        self.ending.retain(|thread| !thread.is_finished());

        let due: Vec<_> = self
            .check_at
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(scope, _)| scope.clone())
            .collect();
        for scope in due {
            self.check_at.remove(&scope);
            self.tasks.push_back(Task {
                kind: JobType::Update,
                script_url: scope.clone(),
                scope,
                answer: None,
            });
        }

        let over: Vec<_> = self
            .running
            .iter()
            .filter(|(_, worker)| {
                let is_busy = worker.pending > 0 || !worker.is_ready;
                let patience = if is_busy { WORKER_PATIENCE } else { WORKER_REST };
                worker.last_use + patience <= now || worker.thread.is_finished()
            })
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            self.stop_worker(id);
            // Its events will not end any more.
            if self
                .installation
                .as_ref()
                .is_some_and(|installation| installation.worker.id == id)
            {
                let was_started = self.registrations.iter().any(|registration| {
                    registration
                        .installing
                        .as_ref()
                        .is_some_and(|worker| worker.id == id)
                });
                if was_started {
                    self.installed(id, false);
                } else {
                    self.started(id, ServiceWorkerStart::Failed(JobError::TypeError));
                }
            } else {
                self.activated(id);
            }
        }
        self.run_tasks();

        if self.running.is_empty() &&
            self.installation.is_none() &&
            self.check_at.is_empty() &&
            !self.is_reported_idle &&
            self.last_use + MANAGER_REST <= now
        {
            self.is_reported_idle = true;
            let _ = self
                .constellation_sender
                .send(ServiceWorkerManagerMsg::Idle(
                    self.origin.clone(),
                    self.received,
                ));
        }
    }

    fn handle(&mut self, message: ServiceWorkerMsg) {
        self.last_use = Instant::now();
        self.is_reported_idle = false;
        if matches!(
            message,
            ServiceWorkerMsg::ForwardDOMMessage(..) |
                ServiceWorkerMsg::HandleJob(..) |
                ServiceWorkerMsg::Fetch(..) |
                ServiceWorkerMsg::AddClient(..) |
                ServiceWorkerMsg::RemoveClient(..) |
                ServiceWorkerMsg::SetNetworkOnlineState(..) |
                ServiceWorkerMsg::Unused(..)
        ) {
            self.received += 1;
        }
        match message {
            ServiceWorkerMsg::ForwardDOMMessage(message, id) => {
                let client = self.clients.get(&message.pipeline_id).cloned();
                let message = ServiceWorkerScriptMsg::Message(
                    MessageData {
                        origin: message.origin,
                        pipeline_id: message.pipeline_id,
                        data: Box::new(message.data),
                    },
                    client.map(Box::new),
                );
                self.send_event(id, message);
            },
            ServiceWorkerMsg::ForwardWorkerMessage {
                data,
                client,
                source,
            } => {
                if let Some(client) = self.clients.get(&client) &&
                    let Some(worker) = self.running.get(&source)
                {
                    let _ = client.callback.send(ServiceWorkerClientMsg::Message(
                        data,
                        source,
                        worker.script_url.clone(),
                    ));
                }
            },
            ServiceWorkerMsg::HandleJob(job) => {
                let Job {
                    job_type,
                    scope_url,
                    script_url,
                    token,
                    client,
                } = job;
                self.tasks.push_back(Task {
                    kind: job_type,
                    scope: scope_url,
                    script_url,
                    answer: Some((token, client)),
                });
            },
            ServiceWorkerMsg::Fetch(fetch) => self.fetch(fetch),
            ServiceWorkerMsg::AddClient(client) => {
                // The page may know a registration from before its latest change.
                for registration in &self.registrations {
                    let _ = client.callback.send(ServiceWorkerClientMsg::Changed(
                        Box::new(registration.clone()),
                        vec![],
                    ));
                }
                self.clients.insert(client.id, client);
            },
            ServiceWorkerMsg::RemoveClient(page) => {
                self.clients.remove(&page);
            },
            ServiceWorkerMsg::SetNetworkOnlineState(online) => {
                self.init.online = online;
                for worker in self.running.values() {
                    let _ = worker
                        .sender
                        .send(ServiceWorkerScriptMsg::SetNetworkOnlineState(online));
                }
            },
            ServiceWorkerMsg::Started(id, result) => self.started(id, result),
            ServiceWorkerMsg::EventDone(id, kind, succeeded) => {
                if let Some(worker) = self.running.get_mut(&id) {
                    worker.pending = worker.pending.saturating_sub(1);
                    worker.last_use = Instant::now();
                }
                match kind {
                    ServiceWorkerEvent::Install => self.installed(id, succeeded),
                    ServiceWorkerEvent::Activate => self.activated(id),
                    ServiceWorkerEvent::Other => {},
                }
            },
            ServiceWorkerMsg::Unused(scope) => self.try_activate(&scope, true),
            ServiceWorkerMsg::SkipWaiting(id) => {
                self.skip_waiting.insert(id);
                let scope = self.registrations.iter().find_map(|registration| {
                    let waiting = registration.waiting.as_ref()?;
                    (waiting.id == id).then(|| registration.scope.clone())
                });
                if let Some(scope) = scope {
                    self.try_activate(&scope, false);
                }
            },
            ServiceWorkerMsg::Claim(id, token) => {
                let done = self.claim(id);
                self.tell_worker(id, ServiceWorkerScriptMsg::Claimed(token, done));
            },
            ServiceWorkerMsg::MatchClients {
                worker,
                token,
                include_uncontrolled,
            } => {
                let mut clients: Vec<_> = self.clients.values().cloned().collect();
                if !include_uncontrolled {
                    let scope = self.registrations.iter().find_map(|registration| {
                        let active = registration.active.as_ref()?;
                        (active.id == worker).then(|| registration.scope.clone())
                    });
                    let pages = scope.map_or(vec![], |scope| self.clients_of(&scope));
                    clients.retain(|client| pages.contains(&client.id));
                }
                self.tell_worker(worker, ServiceWorkerScriptMsg::Clients(token, clients));
            },
            ServiceWorkerMsg::Exit => {},
        }
    }

    fn tell_worker(&self, id: ServiceWorkerId, message: ServiceWorkerScriptMsg) {
        if let Some(worker) = self.running.get(&id) {
            let _ = worker.sender.send(message);
        }
    }

    /// Sends an event whose end the worker tells, and starts the worker if necessary.
    fn send_event(&mut self, id: ServiceWorkerId, message: ServiceWorkerScriptMsg) {
        if !self.running.contains_key(&id) {
            let found = self.registrations.iter().find_map(|registration| {
                [
                    &registration.installing,
                    &registration.waiting,
                    &registration.active,
                ]
                .into_iter()
                .flatten()
                .find(|worker| worker.id == id)
                .map(|worker| (worker.clone(), registration.clone()))
            });
            let Some((worker, registration)) = found else {
                return;
            };
            self.start_worker(&worker, registration, false, None);
        }
        if let Some(worker) = self.running.get_mut(&id) {
            worker.pending += 1;
            worker.last_use = Instant::now();
            let _ = worker.sender.send(message);
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#run-service-worker-algorithm>
    fn start_worker(
        &mut self,
        worker: &WorkerEntry,
        registration: WorkerRegistration,
        is_new: bool,
        old_key: Option<String>,
    ) {
        let (sender, receiver) = unbounded();
        let (control, control_receiver) = unbounded();
        let (context_sender, context_receiver) = unbounded();
        let closing = Arc::new(AtomicBool::new(false));
        let mut init = self.init.clone();
        init.worker_id = WorkerId(Uuid::new_v4());
        let thread = ServiceWorkerGlobalScope::run_serviceworker_scope(
            init,
            ServiceWorkerStartInfo {
                id: worker.id,
                key: worker.key.clone(),
                script_url: worker.script_url.clone(),
                registration,
                is_new,
                old_key,
            },
            sender.clone(),
            receiver,
            self.own_sender.clone(),
            control_receiver,
            context_sender,
            closing.clone(),
            self.font_context.clone(),
        );
        let Ok(context) = context_receiver.recv() else {
            error!("A service worker could not start");
            return;
        };
        self.running.insert(
            worker.id,
            Running {
                sender,
                control,
                context,
                closing,
                thread,
                script_url: worker.script_url.clone(),
                is_ready: false,
                pending: 0,
                last_use: Instant::now(),
            },
        );
    }

    fn stop_worker(&mut self, id: ServiceWorkerId) {
        if let Some(worker) = self.running.remove(&id) {
            self.ending.push(worker.end());
        }
    }

    fn registration(&mut self, scope: &ServoUrl) -> Option<&mut WorkerRegistration> {
        self.registrations
            .iter_mut()
            .find(|registration| registration.scope == *scope)
    }

    fn tell_network(&self, message: WorkerRegistryMsg) {
        let _ = self
            .init
            .resource_threads
            .core_thread
            .send(CoreResourceMsg::ServiceWorker(message));
    }

    /// The registrations of the origin that the network knows.
    fn known_registrations(&self) -> Option<Vec<WorkerRegistration>> {
        let (callback, receiver) = GenericCallback::new_blocking().ok()?;
        self.tell_network(WorkerRegistryMsg::Of(self.origin.clone(), callback));
        receiver.recv().ok()
    }

    /// The pages that a registration controls.
    fn clients_of(&self, scope: &ServoUrl) -> Vec<PipelineId> {
        let Some((sender, receiver)) = generic_channel::channel() else {
            return vec![];
        };
        self.tell_network(WorkerRegistryMsg::ClientsOf(scope.clone(), sender));
        receiver.recv().unwrap_or_default()
    }

    /// <https://w3c.github.io/ServiceWorker/#update-registration-state> and
    /// <https://w3c.github.io/ServiceWorker/#update-state-algorithm> for all who must know.
    fn publish(
        &self,
        registration: &WorkerRegistration,
        states: &[(ServiceWorkerId, ServiceWorkerState)],
    ) {
        self.tell_network(if registration.newest().is_some() {
            WorkerRegistryMsg::Set(Box::new(registration.clone()))
        } else {
            WorkerRegistryMsg::Remove(registration.scope.clone())
        });
        for client in self.clients.values() {
            let _ = client.callback.send(ServiceWorkerClientMsg::Changed(
                Box::new(registration.clone()),
                states.to_vec(),
            ));
        }
        for worker in self.running.values() {
            let _ = worker.sender.send(ServiceWorkerScriptMsg::Changed(
                Box::new(registration.clone()),
                states.to_vec(),
            ));
        }
    }

    fn delete_scripts(&self, worker: &WorkerEntry) {
        let Ok(callback) = GenericCallback::new(|_| {}) else {
            return;
        };
        let _ = self
            .init
            .storage_threads
            .send(CacheStorageThreadMessage::Run {
                origin: self.origin.clone(),
                operation: CacheOperation::Delete(CacheName::Scripts(worker.key.clone())),
                callback,
            });
    }

    /// <https://w3c.github.io/ServiceWorker/#clear-registration-algorithm>
    ///
    /// Workers that run may finish what they do.
    fn remove_registration(&mut self, scope: &ServoUrl) -> Option<WorkerRegistration> {
        let at = self
            .registrations
            .iter()
            .position(|registration| registration.scope == *scope)?;
        let mut registration = self.registrations.remove(at);
        let mut states = vec![];
        for worker in [
            registration.installing.take(),
            registration.waiting.take(),
            registration.active.take(),
        ]
        .into_iter()
        .flatten()
        {
            self.delete_scripts(&worker);
            self.skip_waiting.remove(&worker.id);
            states.push((worker.id, ServiceWorkerState::Redundant));
        }
        self.held_fetches.retain(|fetch| fetch.scope != *scope);
        self.check_at.remove(scope);
        self.checked.remove(scope);
        self.publish(&registration, &states);
        Some(registration)
    }

    /// <https://w3c.github.io/ServiceWorker/#run-job>
    fn run_tasks(&mut self) {
        while self.installation.is_none() &&
            let Some(task) = self.tasks.pop_front()
        {
            // The user may have deleted the data of the site.
            if let Some(known) = self.known_registrations() {
                let gone: Vec<_> = self
                    .registrations
                    .iter()
                    .filter(|registration| {
                        !known.iter().any(|other| other.scope == registration.scope)
                    })
                    .map(|registration| registration.scope.clone())
                    .collect();
                for scope in gone {
                    self.remove_registration(&scope);
                }
            }
            match task.kind {
                JobType::Register => self.register(task),
                JobType::Unregister => self.unregister(task),
                JobType::Update => self.update(task),
            }
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#register-algorithm>
    fn register(&mut self, mut task: Task) {
        let known = self.registration(&task.scope).cloned();
        if let Some(registration) = &known &&
            registration
                .newest()
                .is_some_and(|worker| worker.script_url == task.script_url)
        {
            return task.finish(Ok(known.map(Box::new)));
        }
        let registration = known.unwrap_or_else(|| WorkerRegistration {
            id: ServiceWorkerRegistrationId::new(),
            scope: task.scope.clone(),
            installing: None,
            waiting: None,
            active: None,
        });
        self.load_new_worker(task, registration, None);
    }

    /// <https://w3c.github.io/ServiceWorker/#unregister-algorithm>
    fn unregister(&mut self, mut task: Task) {
        let registration = self.remove_registration(&task.scope);
        task.finish(Ok(registration.map(Box::new)));
    }

    /// <https://w3c.github.io/ServiceWorker/#update-algorithm>
    fn update(&mut self, mut task: Task) {
        let registration = self.registration(&task.scope).cloned();
        let Some((registration, newest)) = registration.and_then(|registration| {
            let newest = registration.newest()?.clone();
            Some((registration, newest))
        }) else {
            return task.finish(Err(JobError::TypeError));
        };
        self.checked.insert(task.scope.clone(), Instant::now());
        task.script_url = newest.script_url;
        self.load_new_worker(task, registration, Some(newest.key));
    }

    fn load_new_worker(
        &mut self,
        mut task: Task,
        registration: WorkerRegistration,
        old_key: Option<String>,
    ) {
        let worker = WorkerEntry {
            id: ServiceWorkerId::new(),
            key: Uuid::new_v4().to_string(),
            script_url: task.script_url.clone(),
            state: ServiceWorkerState::Parsed,
            handles_fetch: false,
        };
        // A new registration counts as soon as its worker installs.
        let id = registration.id;
        self.start_worker(&worker, registration, true, old_key);
        if self.running.contains_key(&worker.id) {
            self.installation = Some(Installation {
                task,
                registration: id,
                worker,
            });
        } else {
            task.finish(Err(JobError::TypeError));
        }
    }

    /// The script of a worker ran, or could not.
    fn started(&mut self, id: ServiceWorkerId, result: ServiceWorkerStart) {
        if let Some(worker) = self.running.get_mut(&id) {
            worker.is_ready = true;
            worker.last_use = Instant::now();
        }
        let is_new = self
            .installation
            .as_ref()
            .is_some_and(|installation| installation.worker.id == id);
        if !is_new {
            if matches!(result, ServiceWorkerStart::Ready { .. }) {
                return;
            }
            // The scripts of an installed worker are gone. A page registers it again.
            self.stop_worker(id);
            let scope = self.registrations.iter().find_map(|registration| {
                [&registration.waiting, &registration.active]
                    .into_iter()
                    .flatten()
                    .any(|worker| worker.id == id)
                    .then(|| registration.scope.clone())
            });
            if let Some(scope) = scope {
                warn!("The scripts of the service worker for {scope} are missing");
                self.remove_registration(&scope);
            }
            return;
        }

        let handles_fetch = match result {
            ServiceWorkerStart::Ready { handles_fetch } => handles_fetch,
            ServiceWorkerStart::Unchanged | ServiceWorkerStart::Failed(_) => {
                self.stop_worker(id);
                let Some(mut installation) = self.installation.take() else {
                    return;
                };
                let answer = match result {
                    ServiceWorkerStart::Failed(error) => Err(error),
                    _ => Ok(self
                        .registration(&installation.task.scope)
                        .cloned()
                        .map(Box::new)),
                };
                return installation.task.finish(answer);
            },
        };

        // <https://w3c.github.io/ServiceWorker/#installation-algorithm>
        let Some(installation) = &mut self.installation else {
            return;
        };
        installation.worker.state = ServiceWorkerState::Installing;
        installation.worker.handles_fetch = handles_fetch;
        let scope = installation.task.scope.clone();
        let at = self
            .registrations
            .iter()
            .position(|registration| registration.scope == scope)
            .unwrap_or_else(|| {
                self.registrations.push(WorkerRegistration {
                    id: installation.registration,
                    scope,
                    installing: None,
                    waiting: None,
                    active: None,
                });
                self.registrations.len() - 1
            });
        self.registrations[at].installing = Some(installation.worker.clone());
        let registration = self.registrations[at].clone();
        // The promise comes first, so that the page can listen for `updatefound`.
        installation
            .task
            .finish(Ok(Some(Box::new(registration.clone()))));
        self.publish(&registration, &[(id, ServiceWorkerState::Installing)]);
        self.send_event(
            id,
            ServiceWorkerScriptMsg::Lifecycle(ServiceWorkerEvent::Install),
        );
    }

    /// The steps of <https://w3c.github.io/ServiceWorker/#installation-algorithm> after the event.
    fn installed(&mut self, id: ServiceWorkerId, succeeded: bool) {
        if self
            .installation
            .as_ref()
            .is_none_or(|installation| installation.worker.id != id)
        {
            return;
        }
        let Some(Installation { task, .. }) = self.installation.take() else {
            return;
        };
        let scope = task.scope;
        let Some(registration) = self.registration(&scope) else {
            return self.stop_worker(id);
        };
        let Some(mut worker) = registration.installing.take() else {
            return;
        };
        if !succeeded {
            let registration = registration.clone();
            self.publish(&registration, &[(id, ServiceWorkerState::Redundant)]);
            if registration.newest().is_none() {
                self.registrations.retain(|other| other.scope != scope);
            }
            self.skip_waiting.remove(&id);
            self.delete_scripts(&worker);
            return self.stop_worker(id);
        }
        worker.state = ServiceWorkerState::Installed;
        let replaced = registration.waiting.replace(worker);
        let registration = registration.clone();
        let mut states = vec![(id, ServiceWorkerState::Installed)];
        if let Some(replaced) = replaced {
            states.push((replaced.id, ServiceWorkerState::Redundant));
            self.skip_waiting.remove(&replaced.id);
            self.delete_scripts(&replaced);
            self.stop_worker(replaced.id);
        }
        self.publish(&registration, &states);
        self.try_activate(&scope, false);
    }

    /// <https://w3c.github.io/ServiceWorker/#try-activate-algorithm>
    fn try_activate(&mut self, scope: &ServoUrl, is_unused: bool) {
        let Some(registration) = self.registration(scope).cloned() else {
            return;
        };
        let Some(waiting) = &registration.waiting else {
            return;
        };
        let may_activate = match &registration.active {
            Some(active) if active.state == ServiceWorkerState::Activating => false,
            Some(_) => {
                is_unused ||
                    self.skip_waiting.contains(&waiting.id) ||
                    self.clients_of(scope).is_empty()
            },
            None => true,
        };
        if may_activate {
            self.activate(registration);
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#activation-algorithm>
    fn activate(&mut self, mut registration: WorkerRegistration) {
        let Some(mut worker) = registration.waiting.take() else {
            return;
        };
        let id = worker.id;
        self.skip_waiting.remove(&id);
        worker.state = ServiceWorkerState::Activating;
        let mut states = vec![];
        // The old worker finishes what it does, and ends when it has nothing more to do.
        if let Some(old) = registration.active.replace(worker) {
            states.push((old.id, ServiceWorkerState::Redundant));
            self.delete_scripts(&old);
        }
        states.push((id, ServiceWorkerState::Activating));
        if let Some(other) = self.registration(&registration.scope) {
            *other = registration.clone();
        }
        self.publish(&registration, &states);
        let pages = self.clients_of(&registration.scope);
        self.tell_controlled(&registration, &pages);
        self.send_event(
            id,
            ServiceWorkerScriptMsg::Lifecycle(ServiceWorkerEvent::Activate),
        );
    }

    fn activated(&mut self, id: ServiceWorkerId) {
        let found = self.registrations.iter_mut().find_map(|registration| {
            let active = registration.active.as_mut()?;
            if active.id != id || active.state != ServiceWorkerState::Activating {
                return None;
            }
            active.state = ServiceWorkerState::Activated;
            Some(registration.clone())
        });
        let Some(registration) = found else {
            return;
        };
        self.publish(&registration, &[(id, ServiceWorkerState::Activated)]);
        let (ready, others) = std::mem::take(&mut self.held_fetches)
            .into_iter()
            .partition(|fetch| fetch.scope == registration.scope);
        self.held_fetches = others;
        for fetch in ready {
            self.fetch(fetch);
        }
        self.try_activate(&registration.scope, false);
    }

    /// Tells pages about their controller.
    fn tell_controlled(&self, registration: &WorkerRegistration, pages: &[PipelineId]) {
        for page in pages {
            if let Some(client) = self.clients.get(page) {
                let _ = client
                    .callback
                    .send(ServiceWorkerClientMsg::Controlled(Box::new(
                        registration.clone(),
                    )));
            }
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#clients-claim>
    fn claim(&self, id: ServiceWorkerId) -> bool {
        let Some(registration) = self.registrations.iter().find(|registration| {
            registration
                .active
                .as_ref()
                .is_some_and(|active| active.id == id)
        }) else {
            return false;
        };
        let controlled = self.clients_of(&registration.scope);
        let pages: Vec<_> = self
            .clients
            .values()
            .filter(|client| {
                !controlled.contains(&client.id) &&
                    WorkerRegistration::matching(&self.registrations, &client.url)
                        .is_some_and(|best| best.id == registration.id)
            })
            .map(|client| client.id)
            .collect();
        self.tell_network(WorkerRegistryMsg::Control(
            registration.scope.clone(),
            pages.clone(),
        ));
        self.tell_controlled(registration, &pages);
        true
    }

    /// <https://w3c.github.io/ServiceWorker/#handle-fetch>. The network answers requests that
    /// are dropped here.
    fn fetch(&mut self, fetch: Box<WorkerFetch>) {
        let Some(active) = self
            .registration(&fetch.scope)
            .and_then(|registration| registration.active.clone())
        else {
            return;
        };
        if fetch.is_navigation() {
            let now = Instant::now();
            let is_due = self
                .checked
                .get(&fetch.scope)
                .is_none_or(|checked| *checked + UPDATE_INTERVAL <= now);
            if is_due {
                self.check_at
                    .insert(fetch.scope.clone(), now + UPDATE_DELAY);
            }
        }
        if active.state == ServiceWorkerState::Activating {
            return self.held_fetches.push(fetch);
        }
        self.send_event(active.id, ServiceWorkerScriptMsg::Fetch(fetch));
    }
}
