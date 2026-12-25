/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender};
#[cfg(feature = "devtools")]
use devtools_traits::DevtoolScriptControlMsg;
use dom_struct::dom_struct;
use fonts::FontContext;
use http::header::{HeaderMap, HeaderName, HeaderValue};
use hyper_serde::Serde;
use js::context::{JSContext, RawJSContext};
use js::jsapi::JS_AddInterruptCallback;
use js::jsval::UndefinedValue;
use js::realm::CurrentRealm;
use mime::Mime;
use net_traits::Metadata;
use net_traits::blob_url_store::UrlWithBlobClaim;
use net_traits::request::{
    CacheMode, CredentialsMode, Destination, InsecureRequestsPolicy, ParserMetadata, RedirectMode,
    RequestBuilder, RequestMode, ServiceWorkersMode,
};
use net_traits::service_worker::{WorkerFetch, WorkerRegistration};
use rand::random;
use script_bindings::cell::DomRefCell;
use script_bindings::interfaces::HasOrigin;
use servo_base::generic_channel::{GenericCallback, GenericSend, GenericSender};
use servo_base::id::{PipelineId, ScriptEventLoopId, ServiceWorkerId};
use servo_constellation_traits::{
    JobError, ServiceWorkerClient, ServiceWorkerEvent, ServiceWorkerMsg, ServiceWorkerStart,
    ServiceWorkerState, WorkerGlobalScopeInit,
};
use servo_url::{MutableOrigin, ServoUrl};
use storage_traits::cache_storage::{
    CacheAnswer, CacheName, CacheOperation, CacheQuery, CacheStorageThreadMessage, StoredHead,
    StoredKind, StoredRequest, StoredResponse,
};
use style::thread_state::{self, ThreadState};
use stylo_atoms::Atom;

use crate::dom::CookieStore;
use crate::dom::abstractworker::{MessageData, WorkerScriptMsg};
use crate::dom::abstractworkerglobalscope::{WorkerEventLoopMethods, run_worker_event_loop};
use crate::dom::bindings::codegen::Bindings::ServiceWorkerGlobalScopeBinding;
use crate::dom::bindings::codegen::Bindings::ServiceWorkerGlobalScopeBinding::ServiceWorkerGlobalScopeMethods;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::WorkerType;
use crate::dom::bindings::codegen::UnionTypes::ClientOrServiceWorkerOrMessagePort;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::structuredclone;
use crate::dom::bindings::trace::CustomTraceable;
use crate::dom::bindings::utils::define_all_exposed_interfaces;
use crate::dom::clients::Clients;
use crate::dom::csp::Violation;
use crate::dom::dedicatedworkerglobalscope::AutoWorkerReset;
use crate::dom::eventtarget::EventTarget;
use crate::dom::extendableevent::ExtendableEvent;
use crate::dom::extendablemessageevent::ExtendableMessageEvent;
use crate::dom::fetch::response::{from_stored_headers, to_stored_headers};
use crate::dom::fetchevent::FetchEvent;
use crate::dom::globalscope::GlobalScope;
use crate::dom::htmlscriptelement::SCRIPT_JS_MIMES;
use crate::dom::promise::{Promise, RootedPromise};
use crate::dom::serviceworker::serviceworkerregistration::ServiceWorkerRegistration;
use crate::dom::serviceworkercontainer::ServiceWorkerContainer;
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::dom::windowclient::WindowClient;
use crate::dom::worker::TrustedWorkerAddress;
use crate::dom::workerglobalscope::WorkerGlobalScope;
use crate::fetch::fetch::{CspViolationsProcessor, RequestWithGlobalScope, load_whole_resource};
use crate::messaging::{CommonScriptMsg, ScriptEventLoopSender};
use crate::realms::enter_auto_realm;
use crate::runtime::script_runtime::{IntroductionType, Runtime, ThreadSafeJSContext};
use crate::scripting::fetching_options::ScriptFetchOptions;
use crate::scripting::script_execution::{RethrowErrors, ScriptOptions};
use crate::tasks::task_queue::{QueuedTask, QueuedTaskConversion, TaskQueue};

/// Messages used to control service worker event loop
#[derive(MallocSizeOf)]
pub(crate) enum ServiceWorkerScriptMsg {
    /// Message common to all workers
    CommonWorker(WorkerScriptMsg),
    /// An event that changes the state of the worker
    Lifecycle(#[ignore_malloc_size_of = "small"] ServiceWorkerEvent),
    /// A request of a page
    Fetch(#[ignore_malloc_size_of = "short-lived"] Box<WorkerFetch>),
    /// `postMessage` of a page, if that uses service workers itself
    Message(
        MessageData,
        #[ignore_malloc_size_of = "short-lived"] Option<Box<ServiceWorkerClient>>,
    ),
    /// The answer to `ServiceWorkerMsg::MatchClients`
    Clients(
        u64,
        #[ignore_malloc_size_of = "short-lived"] Vec<ServiceWorkerClient>,
    ),
    /// The answer to `ServiceWorkerMsg::Claim`
    Claimed(u64, bool),
    /// The registration of the worker, or a state in it, is different now.
    Changed(
        #[ignore_malloc_size_of = "short-lived"] Box<WorkerRegistration>,
        #[ignore_malloc_size_of = "short-lived"] Vec<(ServiceWorkerId, ServiceWorkerState)>,
    ),
    /// Wake-up call from the task queue.
    WakeUp,
    /// Message to set online state on service worker
    SetNetworkOnlineState(bool),
}

impl QueuedTaskConversion for ServiceWorkerScriptMsg {
    fn pipeline_id(&self) -> Option<PipelineId> {
        // Workers always return None, since the pipeline_id is only used to check for document activity,
        // and this check does not apply to worker event-loops.
        None
    }

    fn into_queued_task(self) -> Option<QueuedTask> {
        let script_msg = match self {
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(script_msg)) => script_msg,
            _ => return None,
        };
        let (event_category, task, pipeline_id, task_source) = match script_msg {
            CommonScriptMsg::Task(category, boxed, pipeline_id, task_source) => {
                (category, boxed, pipeline_id, task_source)
            },
            _ => return None,
        };
        Some(QueuedTask {
            worker: None,
            event_category,
            task,
            pipeline_id,
            task_source,
        })
    }

    fn from_queued_task(queued_task: QueuedTask) -> Self {
        let script_msg = CommonScriptMsg::Task(
            queued_task.event_category,
            queued_task.task,
            queued_task.pipeline_id,
            queued_task.task_source,
        );
        ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(script_msg))
    }

    fn inactive_msg() -> Self {
        // Inactive is only relevant in the context of a browsing-context event-loop.
        panic!("Workers should never receive messages marked as inactive");
    }

    fn wake_up_msg() -> Self {
        ServiceWorkerScriptMsg::WakeUp
    }

    fn is_wake_up(&self) -> bool {
        matches!(self, ServiceWorkerScriptMsg::WakeUp)
    }
}

/// Messages sent from the owning registration.
pub(crate) enum ServiceWorkerControlMsg {
    /// Shutdown.
    Exit,
}

pub(crate) enum MixedMessage {
    ServiceWorker(ServiceWorkerScriptMsg),
    #[cfg(feature = "devtools")]
    Devtools(DevtoolScriptControlMsg),
    Control(ServiceWorkerControlMsg),
    Timer,
}

struct ServiceWorkerCspProcessor {}

impl CspViolationsProcessor for ServiceWorkerCspProcessor {
    fn process_csp_violations(&self, _cx: &mut JSContext, _violations: Vec<Violation>) {}
}

#[dom_struct]
pub(crate) struct ServiceWorkerGlobalScope {
    workerglobalscope: WorkerGlobalScope,

    #[no_trace]
    task_queue: TaskQueue<ServiceWorkerScriptMsg>,

    own_sender: Sender<ServiceWorkerScriptMsg>,

    #[no_trace]
    swmanager_sender: GenericSender<ServiceWorkerMsg>,

    /// A receiver of control messages,
    /// currently only used to signal shutdown.
    #[no_trace]
    control_receiver: Receiver<ServiceWorkerControlMsg>,

    #[no_trace]
    worker_id: ServiceWorkerId,

    /// <https://w3c.github.io/ServiceWorker/#dfn-containing-service-worker-registration>
    #[no_trace]
    #[ignore_malloc_size_of = "small"]
    registration: DomRefCell<WorkerRegistration>,

    #[no_trace]
    #[ignore_malloc_size_of = "Freed after the installation"]
    scripts: DomRefCell<Scripts>,

    clients: MutNullableDom<Clients>,

    /// For the jobs that the worker itself starts.
    container: MutNullableDom<ServiceWorkerContainer>,

    /// <https://cookiestore.spec.whatwg.org/#globals>
    cookie_store: MutNullableDom<CookieStore>,
}

/// What a worker thread runs.
pub(crate) struct ServiceWorkerStartInfo {
    pub(crate) id: ServiceWorkerId,
    /// The name of its stored scripts.
    pub(crate) key: String,
    pub(crate) script_url: ServoUrl,
    pub(crate) registration: WorkerRegistration,
    /// Whether the worker is new, so that its scripts come from the network.
    pub(crate) is_new: bool,
    /// The stored scripts of the worker that an update check compares with.
    pub(crate) old_key: Option<String>,
}

/// <https://w3c.github.io/ServiceWorker/#dfn-script-resource-map>
struct Scripts {
    key: String,
    /// Scripts from the network that are not stored yet. `None` as soon as the worker is
    /// installed, from when on it cannot load others.
    fetched: Option<Vec<(ServoUrl, StoredResponse)>>,
}

impl Scripts {
    fn request(url: &ServoUrl) -> StoredRequest {
        StoredRequest {
            method: "GET".to_owned(),
            url: url.as_str().to_owned(),
            headers: vec![],
        }
    }
}

impl WorkerEventLoopMethods for ServiceWorkerGlobalScope {
    type WorkerMsg = ServiceWorkerScriptMsg;
    type ControlMsg = ServiceWorkerControlMsg;
    type Event = MixedMessage;

    fn task_queue(&self) -> &TaskQueue<ServiceWorkerScriptMsg> {
        &self.task_queue
    }

    fn handle_event(&self, event: MixedMessage, cx: &mut JSContext) -> bool {
        self.handle_mixed_message(event, cx)
    }

    fn handle_worker_post_event(
        &self,
        _worker: &TrustedWorkerAddress,
    ) -> Option<AutoWorkerReset<'_>> {
        None
    }

    fn from_control_msg(msg: ServiceWorkerControlMsg) -> MixedMessage {
        MixedMessage::Control(msg)
    }

    fn from_worker_msg(msg: ServiceWorkerScriptMsg) -> MixedMessage {
        MixedMessage::ServiceWorker(msg)
    }

    #[cfg(feature = "devtools")]
    fn from_devtools_msg(msg: DevtoolScriptControlMsg) -> MixedMessage {
        MixedMessage::Devtools(msg)
    }

    fn from_timer_msg() -> MixedMessage {
        MixedMessage::Timer
    }

    fn control_receiver(&self) -> &Receiver<ServiceWorkerControlMsg> {
        &self.control_receiver
    }
}

impl ServiceWorkerGlobalScope {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cx: &mut JSContext,
        init: WorkerGlobalScopeInit,
        start: &ServiceWorkerStartInfo,
        runtime: Runtime,
        own_sender: Sender<ServiceWorkerScriptMsg>,
        receiver: Receiver<ServiceWorkerScriptMsg>,
        swmanager_sender: GenericSender<ServiceWorkerMsg>,
        control_receiver: Receiver<ServiceWorkerControlMsg>,
        closing: Arc<AtomicBool>,
        font_context: Arc<FontContext>,
    ) -> DomRoot<ServiceWorkerGlobalScope> {
        let scope = Box::new(ServiceWorkerGlobalScope {
            workerglobalscope: WorkerGlobalScope::new_inherited(
                init,
                DOMString::new(),
                WorkerType::Classic,
                start.script_url.clone(),
                runtime,
                None,
                closing,
                #[cfg(feature = "webgpu")]
                Arc::new(IdentityHub::default()),
                // FIXME: investigate what environment this value comes from for service workers.
                InsecureRequestsPolicy::DoNotUpgrade,
                font_context,
                Some(ScriptEventLoopSender::ServiceWorker(own_sender.clone())),
            ),
            task_queue: TaskQueue::new(receiver),
            own_sender,
            swmanager_sender,
            control_receiver,
            worker_id: start.id,
            registration: DomRefCell::new(start.registration.clone()),
            scripts: DomRefCell::new(Scripts {
                key: start.key.clone(),
                fetched: start.is_new.then(Vec::new),
            }),
            clients: Default::default(),
            container: Default::default(),
            cookie_store: Default::default(),
        });
        ServiceWorkerGlobalScopeBinding::Wrap::<crate::DomTypeHolder>(cx, &scope.origin(), scope)
    }

    /// Gets the main script. `None` if an update check found nothing new.
    fn load_main_script(
        &self,
        cx: &mut JSContext,
        start: &ServiceWorkerStartInfo,
    ) -> Result<Option<StoredResponse>, JobError> {
        if !start.is_new {
            return self
                .stored_script(&start.script_url)
                .map(Some)
                .ok_or(JobError::TypeError);
        }
        let script = self.fetch_script(cx, &start.script_url, true)?;

        // Step 9 of the update algorithm: whether the scope is allowed.
        let allowed = script
            .head
            .headers
            .iter()
            .find(|(name, _)| name == "service-worker-allowed")
            .map(|(_, value)| String::from_utf8_lossy(value).into_owned());
        let allowed = start
            .script_url
            .join(allowed.as_deref().unwrap_or("./"))
            .map_err(|_| JobError::SecurityError)?;
        let scope = &start.registration.scope;
        if allowed.origin() != scope.origin() || !scope.path().starts_with(allowed.path()) {
            return Err(JobError::SecurityError);
        }

        let mut fetched = vec![(start.script_url.clone(), script.clone())];
        if let Some(old_key) = &start.old_key &&
            self.is_unchanged(cx, old_key, &script, &mut fetched)
        {
            return Ok(None);
        }
        self.scripts.borrow_mut().fetched = Some(fetched);
        Ok(Some(script))
    }

    /// Whether the scripts of the old worker are the same as those at the server. Collects what
    /// it loads, so that the new worker need not load it again.
    fn is_unchanged(
        &self,
        cx: &mut JSContext,
        old_key: &str,
        script: &StoredResponse,
        fetched: &mut Vec<(ServoUrl, StoredResponse)>,
    ) -> bool {
        let cache = CacheName::Scripts(old_key.to_owned());
        let query = CacheQuery {
            ignore_vary: true,
            ..Default::default()
        };
        let requests = self.run_at_storage(CacheOperation::Requests {
            cache: cache.clone(),
            request: None,
            query,
        });
        let responses = self.run_at_storage(CacheOperation::Match {
            cache: Some(cache),
            request: None,
            query,
            only_first: false,
        });
        let (Some(CacheAnswer::Requests(requests)), Some(CacheAnswer::Responses(responses))) =
            (requests, responses)
        else {
            return false;
        };
        let main_url = fetched[0].0.clone();
        let mut is_known = false;
        for (request, response) in requests.into_iter().zip(responses) {
            let Ok(url) = ServoUrl::parse(&request.url) else {
                return false;
            };
            if url == main_url {
                if response.body != script.body {
                    return false;
                }
                is_known = true;
                continue;
            }
            // A script that cannot be loaded now is no reason for an update.
            if let Ok(current) = self.fetch_script(cx, &url, false) {
                let is_same = current.body == response.body;
                fetched.push((url, current));
                if !is_same {
                    return false;
                }
            }
        }
        is_known
    }

    /// <https://w3c.github.io/ServiceWorker/#run-service-worker-algorithm>
    #[expect(unsafe_code)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_serviceworker_scope(
        init: WorkerGlobalScopeInit,
        start: ServiceWorkerStartInfo,
        own_sender: Sender<ServiceWorkerScriptMsg>,
        receiver: Receiver<ServiceWorkerScriptMsg>,
        swmanager_sender: GenericSender<ServiceWorkerMsg>,
        control_receiver: Receiver<ServiceWorkerControlMsg>,
        context_sender: Sender<ThreadSafeJSContext>,
        closing: Arc<AtomicBool>,
        font_context: Arc<FontContext>,
    ) -> JoinHandle<()> {
        thread::Builder::new()
            .name(format!("SW:{}", start.script_url.debug_compact()))
            .spawn(move || {
                thread_state::initialize(ThreadState::SCRIPT | ThreadState::IN_WORKER);
                // There is no parent event loop to inherit from:
                // the service worker manager thread has none installed,
                // so each service worker gets its own, like shared workers do.
                ScriptEventLoopId::install(ScriptEventLoopId::new());
                let script_event_loop_sender =
                    ScriptEventLoopSender::ServiceWorker(own_sender.clone());
                let runtime = Runtime::new(Some(script_event_loop_sender.clone()));
                // SAFETY: We are in a new thread, so this first cx.
                // It is OK to have it separated of runtime here,
                // because it will never outlive it (runtime destruction happens at the end of this function
                let mut cx = unsafe { runtime.cx() };
                let cx = &mut cx;
                let _ = context_sender.send(runtime.thread_safe_js_context());

                let scope = ServiceWorkerGlobalScope::new(
                    cx,
                    init,
                    &start,
                    runtime,
                    own_sender,
                    receiver,
                    swmanager_sender,
                    control_receiver,
                    closing,
                    font_context,
                );
                let worker_global_scope = scope.upcast::<WorkerGlobalScope>();
                let global_scope = scope.upcast::<GlobalScope>();

                unsafe {
                    // Handle interrupt requests
                    JS_AddInterruptCallback(cx.raw_cx(), Some(interrupt_callback));
                }

                let result = match scope.load_main_script(cx, &start) {
                    Ok(Some(script)) => scope.run_main_script(cx, &start, script),
                    Ok(None) => ServiceWorkerStart::Unchanged,
                    Err(error) => ServiceWorkerStart::Failed(error),
                };
                let is_running = matches!(result, ServiceWorkerStart::Ready { .. });
                scope.tell_manager(ServiceWorkerMsg::Started(start.id, result));

                if is_running {
                    let reporter_name = format!("service-worker-reporter-{}", random::<u64>());
                    global_scope.mem_profiler_chan().run_with_memory_reporting(
                        || {
                            // The manager ends the worker as soon as it has nothing to do.
                            while !worker_global_scope.is_closing() {
                                run_worker_event_loop(&*scope, None, cx);
                            }
                        },
                        reporter_name,
                        script_event_loop_sender,
                        CommonScriptMsg::CollectReports,
                    );
                }

                global_scope.tear_down();
                worker_global_scope.clear_js_runtime();
            })
            .expect("Thread spawning failed")
    }

    fn run_main_script(
        &self,
        cx: &mut JSContext,
        start: &ServiceWorkerStartInfo,
        script: StoredResponse,
    ) -> ServiceWorkerStart {
        let worker = self.upcast::<WorkerGlobalScope>();
        let global = self.upcast::<GlobalScope>();
        let mut metadata = Metadata::default(start.script_url.clone());
        metadata.headers = Some(Serde(from_stored_headers(&script.head.headers)));
        let policy_container = global.policy_container();
        worker.process_response_for_workerscope(&metadata, &policy_container);

        // TODO: use AutoWorkerReset as in dedicated worker?
        let mut realm = enter_auto_realm(cx, worker);
        let cx = &mut realm.current_realm();
        define_all_exposed_interfaces(cx, global);
        let (source, _) = encoding_rs::UTF_8.decode_with_bom_removal(&script.body);
        let script = global.create_a_classic_script(
            cx,
            source,
            start.script_url.clone(),
            ScriptOptions::External,
            ScriptFetchOptions::default_classic_script(),
            Some(IntroductionType::WORKER),
            1,
        );
        let result = global.run_a_classic_script(cx, script, RethrowErrors::No, None);
        worker.perform_a_microtask_checkpoint(cx);
        // Step 11 of the update algorithm. An installed worker runs in any case.
        if result.is_err() && start.is_new {
            return ServiceWorkerStart::Failed(JobError::TypeError);
        }
        ServiceWorkerStart::Ready {
            handles_fetch: self
                .upcast::<EventTarget>()
                .has_listeners_for(&Atom::from("fetch")),
        }
    }

    fn handle_mixed_message(&self, msg: MixedMessage, cx: &mut JSContext) -> bool {
        match msg {
            #[cfg(feature = "devtools")]
            MixedMessage::Devtools(msg) => self
                .upcast::<WorkerGlobalScope>()
                .handle_devtools_message(msg, cx),
            MixedMessage::ServiceWorker(msg) => {
                self.handle_script_event(msg, cx);
            },
            MixedMessage::Control(ServiceWorkerControlMsg::Exit) => {
                return false;
            },
            MixedMessage::Timer => {},
        }
        true
    }

    fn handle_script_event(&self, msg: ServiceWorkerScriptMsg, cx: &mut JSContext) {
        match msg {
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(msg)) => {
                self.upcast::<WorkerGlobalScope>().process_event(msg, cx);
            },
            // Messages for service workers come as `Message`.
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::DOMMessage(_)) => {},
            ServiceWorkerScriptMsg::Lifecycle(kind) => {
                let name = match kind {
                    ServiceWorkerEvent::Install => "install",
                    ServiceWorkerEvent::Activate => "activate",
                    ServiceWorkerEvent::Other => return,
                };
                let event = ExtendableEvent::new(cx, self, Atom::from(name), false, false);
                event.run(cx, self, kind);
            },
            ServiceWorkerScriptMsg::Fetch(fetch) => FetchEvent::handle(cx, self, *fetch),
            ServiceWorkerScriptMsg::Message(message, client) => {
                self.handle_message(cx, message, client);
            },
            ServiceWorkerScriptMsg::Clients(token, clients) => {
                self.Clients(cx).found(cx, token, clients);
            },
            ServiceWorkerScriptMsg::Claimed(token, done) => {
                self.Clients(cx).claimed(cx, token, done);
            },
            ServiceWorkerScriptMsg::Changed(registration, states) => {
                self.upcast::<GlobalScope>()
                    .change_service_workers(cx, &registration, &states);
                *self.registration.borrow_mut() = *registration;
            },
            ServiceWorkerScriptMsg::WakeUp => {},
            ServiceWorkerScriptMsg::SetNetworkOnlineState(online) => {
                self.upcast::<WorkerGlobalScope>()
                    .set_network_online_state(online);
            },
        }
    }

    fn handle_message(
        &self,
        cx: &mut JSContext,
        message: MessageData,
        client: Option<Box<ServiceWorkerClient>>,
    ) {
        let global = self.upcast::<GlobalScope>();
        rooted!(&in(cx) let mut data = UndefinedValue());
        let source = client.map(|client| {
            let client = WindowClient::new(
                cx,
                global,
                self.swmanager_sender.clone(),
                self.worker_id,
                *client,
            );
            ClientOrServiceWorkerOrMessagePort::Client(DomRoot::upcast(client))
        });
        match structuredclone::read(cx, global, *message.data, data.handle_mut()) {
            Ok(ports) => ExtendableMessageEvent::dispatch_jsval(
                cx,
                self,
                data.handle(),
                source.as_ref(),
                ports,
            ),
            Err(_) => ExtendableMessageEvent::dispatch_error(cx, self),
        }
    }

    pub(crate) fn event_loop_sender(&self) -> ScriptEventLoopSender {
        ScriptEventLoopSender::ServiceWorker(self.own_sender.clone())
    }

    pub(crate) fn scope_url(&self) -> ServoUrl {
        self.registration.borrow().scope.clone()
    }

    pub(crate) fn container(&self, cx: &mut JSContext) -> DomRoot<ServiceWorkerContainer> {
        self.container
            .or_init(|| ServiceWorkerContainer::new(cx, self.upcast::<GlobalScope>()))
    }

    pub(crate) fn clean_up(&self) {
        if let Some(container) = self.container.get() {
            container.clean_up();
        }
    }

    /// Tells the manager that all promises of an event are settled.
    pub(crate) fn event_done(&self, _cx: &mut JSContext, kind: ServiceWorkerEvent, succeeded: bool) {
        let mut succeeded = succeeded;
        if kind == ServiceWorkerEvent::Install {
            let fetched = self.scripts.borrow_mut().fetched.take().unwrap_or_default();
            if succeeded {
                let entries = fetched
                    .into_iter()
                    .map(|(url, response)| (Scripts::request(&url), response))
                    .collect();
                let name = CacheName::Scripts(self.scripts.borrow().key.clone());
                succeeded = self.run_at_storage(CacheOperation::Put(name, entries)).is_some();
            }
        }
        self.tell_manager(ServiceWorkerMsg::EventDone(self.worker_id, kind, succeeded));
    }

    fn tell_manager(&self, message: ServiceWorkerMsg) {
        let _ = self.swmanager_sender.send(message);
    }

    /// Runs an operation of the cache storage and waits for its end.
    fn run_at_storage(&self, operation: CacheOperation) -> Option<CacheAnswer> {
        let (callback, receiver) = GenericCallback::new_blocking().ok()?;
        let global = self.upcast::<GlobalScope>();
        let message = CacheStorageThreadMessage::Run {
            origin: global.origin().immutable().clone(),
            operation,
            callback,
        };
        global.storage_threads().send(message).ok()?;
        match receiver.recv() {
            Ok(Ok(answer)) => Some(answer),
            _ => None,
        }
    }

    fn stored_script(&self, url: &ServoUrl) -> Option<StoredResponse> {
        let operation = CacheOperation::Match {
            cache: Some(CacheName::Scripts(self.scripts.borrow().key.clone())),
            request: Some(Scripts::request(url)),
            query: CacheQuery {
                ignore_vary: true,
                ..Default::default()
            },
            only_first: true,
        };
        match self.run_at_storage(operation)? {
            CacheAnswer::Responses(responses) => responses.into_iter().next(),
            _ => None,
        }
    }

    /// Loads a script from the network, as
    /// <https://w3c.github.io/ServiceWorker/#update-algorithm> says.
    fn fetch_script(
        &self,
        cx: &mut JSContext,
        url: &ServoUrl,
        is_main: bool,
    ) -> Result<StoredResponse, JobError> {
        let global = self.upcast::<GlobalScope>();
        let claimed = UrlWithBlobClaim::for_url(url.clone()).map_err(|_| JobError::TypeError)?;
        let mut request = RequestBuilder::new(None, claimed, global.get_referrer())
            .parser_metadata(ParserMetadata::NotParserInserted)
            .use_url_credentials(true)
            .service_workers_mode(ServiceWorkersMode::None)
            .with_global_scope(global);
        if is_main {
            let mut headers = HeaderMap::new();
            headers.insert(
                HeaderName::from_static("service-worker"),
                HeaderValue::from_static("script"),
            );
            request = request
                .destination(Destination::ServiceWorker)
                .mode(RequestMode::SameOrigin)
                .credentials_mode(CredentialsMode::CredentialsSameOrigin)
                .cache_mode(CacheMode::NoCache)
                .redirect_mode(RedirectMode::Error)
                .headers(headers);
        } else {
            request = request
                .destination(Destination::Script)
                .mode(RequestMode::NoCors)
                .credentials_mode(CredentialsMode::Include);
        }
        let (metadata, body, muted_errors) = load_whole_resource(
            request,
            &global.resource_threads().sender(),
            global,
            &ServiceWorkerCspProcessor {},
            cx,
        )
        .map_err(|_| JobError::TypeError)?;
        if !metadata.status.is_success() {
            return Err(JobError::TypeError);
        }
        let is_script = metadata.content_type.as_ref().is_some_and(|content_type| {
            let mime: Mime = content_type.clone().into_inner().into();
            SCRIPT_JS_MIMES.contains(&mime.essence_str())
        });
        if !is_script {
            return Err(JobError::SecurityError);
        }
        let headers = metadata
            .headers
            .as_ref()
            .map(|headers| to_stored_headers(headers))
            .unwrap_or_default();
        Ok(StoredResponse {
            head: StoredHead {
                kind: if muted_errors {
                    StoredKind::Opaque
                } else {
                    StoredKind::Basic
                },
                url: Some(metadata.final_url.into_string()),
                redirected: metadata.redirected,
                status: metadata.status.raw_code(),
                status_text: metadata.status.message().to_vec(),
                headers,
            },
            body,
        })
    }

    /// The part of <https://html.spec.whatwg.org/multipage/#import-scripts-into-worker-global-scope>
    /// that gets a script: its final URL, its source and whether its errors are muted.
    pub(crate) fn import_script(
        &self,
        cx: &mut JSContext,
        url: ServoUrl,
    ) -> Fallible<(ServoUrl, Vec<u8>, bool)> {
        let known = match &self.scripts.borrow().fetched {
            Some(fetched) => fetched
                .iter()
                .find(|(other, _)| *other == url)
                .map(|(_, response)| response.clone()),
            None => None,
        };
        let is_installing = self.scripts.borrow().fetched.is_some();
        let response = match known {
            Some(response) => response,
            None if is_installing => {
                let response = self
                    .fetch_script(cx, &url, false)
                    .map_err(|_| Error::Network(None))?;
                if let Some(fetched) = &mut self.scripts.borrow_mut().fetched {
                    fetched.push((url.clone(), response.clone()));
                }
                response
            },
            None => self.stored_script(&url).ok_or(Error::Network(None))?,
        };
        let final_url = response
            .head
            .url
            .and_then(|url| ServoUrl::parse(&url).ok())
            .unwrap_or(url);
        let muted_errors = response.head.kind == StoredKind::Opaque;
        Ok((final_url, response.body, muted_errors))
    }
}

#[expect(unsafe_code)]
unsafe extern "C" fn interrupt_callback(cx: *mut RawJSContext) -> bool {
    // SAFETY: it is safe to construct a JSContext from engine hook.
    let mut cx = unsafe { JSContext::from_ptr(std::ptr::NonNull::new(cx).unwrap()) };
    let mut realm = CurrentRealm::assert(&mut cx);

    let global = GlobalScope::from_current_realm(&mut realm);
    let worker =
        DomRoot::downcast::<WorkerGlobalScope>(global).expect("global is not a worker scope");
    assert!(worker.is::<ServiceWorkerGlobalScope>());

    // A false response causes the script to terminate
    !worker.is_closing()
}

impl ServiceWorkerGlobalScopeMethods<crate::DomTypeHolder> for ServiceWorkerGlobalScope {
    // https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onmessage
    event_handler!(message, GetOnmessage, SetOnmessage);

    // https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onmessageerror
    event_handler!(messageerror, GetOnmessageerror, SetOnmessageerror);

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-registration>
    fn Registration(&self, cx: &mut JSContext) -> DomRoot<ServiceWorkerRegistration> {
        let registration = self.registration.borrow().clone();
        self.upcast::<GlobalScope>()
            .service_worker_registration(cx, &registration)
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-clients>
    fn Clients(&self, cx: &mut JSContext) -> DomRoot<Clients> {
        self.clients.or_init(|| {
            Clients::new(
                cx,
                self.upcast::<GlobalScope>(),
                self.swmanager_sender.clone(),
                self.worker_id,
            )
        })
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-skipwaiting>
    fn SkipWaiting(&self, cx: &mut JSContext) -> RootedPromise {
        self.tell_manager(ServiceWorkerMsg::SkipWaiting(self.worker_id));
        Promise::new_resolved(cx, self.upcast::<GlobalScope>(), ())
    }

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-oninstall>
    event_handler!(install, GetOninstall, SetOninstall);

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onactivate>
    event_handler!(activate, GetOnactivate, SetOnactivate);

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onfetch>
    event_handler!(fetch, GetOnfetch, SetOnfetch);

    /// <https://cookiestore.spec.whatwg.org/#ServiceWorkerGlobalScope>
    fn CookieStore(&self, cx: &mut JSContext) -> DomRoot<CookieStore> {
        self.cookie_store
            .or_init(|| CookieStore::new(cx, self.upcast::<GlobalScope>()))
    }

    // https://cookiestore.spec.whatwg.org/#dom-serviceworkerglobalscope-oncookiechange
    event_handler!(cookiechange, GetOncookiechange, SetOncookiechange);
}

impl HasOrigin for ServiceWorkerGlobalScope {
    fn origin(&self) -> MutableOrigin {
        self.upcast::<WorkerGlobalScope>().origin()
    }
}
