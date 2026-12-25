/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::default::Default;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsval::UndefinedValue;
use js::realm::CurrentRealm;
use net_traits::CoreResourceMsg;
use net_traits::service_worker::{WorkerRegistration, WorkerRegistryMsg};
use script_bindings::callback::RootedCallback;
use script_bindings::cell::DomRefCell;
use script_bindings::inheritance::Castable;
use script_bindings::reflector::reflect_dom_object;
use servo_base::generic_channel::{self, GenericCallback, GenericSend};
use servo_base::id::ServiceWorkerId;
use servo_constellation_traits::{
    Job, JobError, JobType, ScriptToConstellationMessage, ServiceWorkerClient,
    ServiceWorkerClientMsg, StructuredSerializedData,
};
use servo_url::ServoUrl;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::EventHandlerBinding::EventHandlerNonNull;
use crate::dom::bindings::codegen::Bindings::NavigatorBinding::NavigatorMethods;
use crate::dom::bindings::codegen::Bindings::ServiceWorkerContainerBinding::{
    RegistrationOptions, ServiceWorkerContainerMethods,
};
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::WorkerType;
use crate::dom::bindings::codegen::UnionTypes::WindowProxyOrMessagePortOrServiceWorker;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::bindings::structuredclone;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promise::Promise;
use crate::dom::serviceworker::ServiceWorker;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;
use crate::dom::types::MessageEvent;
use crate::dom::window::Window;
use crate::dom::{RootedPromise, TracedPromise};

/// A job at the manager of the service workers.
#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct PendingJob {
    token: u64,
    is_unregister: bool,
    promise: TracedPromise,
}

/// What to do with the registrations that the network knows.
#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
enum Lookup {
    /// `getRegistration()`
    One(#[no_trace] ServoUrl, TracedPromise),
    /// `getRegistrations()`
    All(TracedPromise),
    /// `ready`
    Ready,
}

type Message = (StructuredSerializedData, ServiceWorkerId, ServoUrl);

/// <https://w3c.github.io/ServiceWorker/#serviceworkercontainer>
///
/// A service worker has one as well for the jobs that it starts, but script cannot see it.
#[dom_struct]
pub(crate) struct ServiceWorkerContainer {
    eventtarget: EventTarget,
    controller: MutNullableDom<ServiceWorker>,
    /// Whether the network was asked for the controller.
    knows_controller: Cell<bool>,
    ready: DomRefCell<Option<TracedPromise>>,
    is_ready: Cell<bool>,

    next_token: Cell<u64>,
    jobs: DomRefCell<Vec<PendingJob>>,
    #[no_trace]
    callback: RefCell<Option<GenericCallback<ServiceWorkerClientMsg>>>,

    /// The questions to the network, which answers them in this order.
    lookups: DomRefCell<VecDeque<Lookup>>,
    #[no_trace]
    lookup_callback: RefCell<Option<GenericCallback<Vec<WorkerRegistration>>>>,

    /// <https://w3c.github.io/ServiceWorker/#dfn-client-message-queue>, until it is enabled.
    #[no_trace]
    #[ignore_malloc_size_of = "short-lived"]
    messages: RefCell<Vec<Message>>,
    takes_messages: Cell<bool>,
}

fn job_error(error: JobError) -> Error {
    match error {
        JobError::TypeError => Error::Type(c"The service worker could not be installed".to_owned()),
        JobError::SecurityError => Error::Security(Some(
            "The service worker is not allowed for this scope".to_owned(),
        )),
    }
}

impl ServiceWorkerContainer {
    fn new_inherited() -> ServiceWorkerContainer {
        ServiceWorkerContainer {
            eventtarget: EventTarget::new_inherited(),
            controller: Default::default(),
            knows_controller: Cell::new(false),
            ready: Default::default(),
            is_ready: Cell::new(false),
            next_token: Cell::new(0),
            jobs: Default::default(),
            callback: Default::default(),
            lookups: Default::default(),
            lookup_callback: Default::default(),
            messages: Default::default(),
            takes_messages: Cell::new(false),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<ServiceWorkerContainer> {
        let container = reflect_dom_object(
            cx,
            Box::new(ServiceWorkerContainer::new_inherited()),
            global,
        );
        if let Some(window) = global.downcast::<Window>() &&
            global.obtain_storage_key().is_some()
        {
            // Without messages from the workers there is no need to wait for them.
            container
                .takes_messages
                .set(
                    window
                        .Document()
                        .navigation_timing()
                        .dom_content_loaded_event_start
                        .get()
                        .is_some(),
                );
            let client = ServiceWorkerClient {
                id: global.pipeline_id(),
                url: global.creation_url(),
                is_top_level: window.is_top_level(),
                callback: container.get_or_setup_callback(),
            };
            let _ = global
                .script_to_constellation_chan()
                .send(ScriptToConstellationMessage::ServiceWorkerClient(client));
        }
        container
    }

    /// The container for the jobs of a global. Dedicated workers have none.
    pub(crate) fn of_global(
        cx: &mut JSContext,
        global: &GlobalScope,
    ) -> Option<DomRoot<ServiceWorkerContainer>> {
        if let Some(window) = global.downcast::<Window>() {
            return Some(window.Navigator(cx).ServiceWorker(cx));
        }
        global
            .downcast::<ServiceWorkerGlobalScope>()
            .map(|worker| worker.container(cx))
    }

    /// The page is gone. The callbacks would keep it in memory.
    pub(crate) fn clean_up(&self) {
        self.callback.borrow_mut().take();
        self.lookup_callback.borrow_mut().take();
        self.jobs.borrow_mut().clear();
        self.lookups.borrow_mut().clear();
    }

    /// Setup the callback for the manager, if this hasn't been done already.
    fn get_or_setup_callback(&self) -> GenericCallback<ServiceWorkerClientMsg> {
        if let Some(callback) = self.callback.borrow().as_ref() {
            return callback.clone();
        }
        let container = Trusted::new(self);
        let task_source = self
            .global()
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let callback = GenericCallback::new(move |message| {
            let container = container.clone();
            let message = match message {
                Ok(message) => message,
                Err(error) => return error!("Broken message for a service worker client: {error:?}"),
            };
            task_source.queue(task!(message_for_service_worker_client: move |cx| {
                container.root().handle_message(cx, message);
            }));
        })
        .expect("Could not create callback");
        *self.callback.borrow_mut() = Some(callback.clone());
        callback
    }

    fn handle_message(&self, cx: &mut JSContext, message: ServiceWorkerClientMsg) {
        let global = self.global();
        match message {
            ServiceWorkerClientMsg::JobDone(token, result) => self.finish_job(cx, token, result),
            ServiceWorkerClientMsg::Changed(registration, states) => {
                global.change_service_workers(cx, &registration, &states);
                self.check_ready(cx, &[*registration]);
            },
            ServiceWorkerClientMsg::Controlled(registration) => {
                let worker = registration
                    .active
                    .as_ref()
                    .map(|worker| global.service_worker(cx, worker));
                self.knows_controller.set(true);
                self.controller.set(worker.as_deref());
                self.upcast::<EventTarget>()
                    .fire_event(cx, Atom::from("controllerchange"));
            },
            ServiceWorkerClientMsg::Message(data, worker, script_url) => {
                if self.takes_messages.get() {
                    self.dispatch_message(cx, (data, worker, script_url));
                } else {
                    self.messages.borrow_mut().push((data, worker, script_url));
                }
            },
        }
    }

    fn finish_job(
        &self,
        cx: &mut JSContext,
        token: u64,
        result: Result<Option<Box<WorkerRegistration>>, JobError>,
    ) {
        let job = {
            let mut jobs = self.jobs.borrow_mut();
            jobs.iter().position(|job| job.token == token).map(|index| {
                let job = jobs.swap_remove(index);
                (job.is_unregister, job.promise.root(cx))
            })
        };
        let Some((is_unregister, promise)) = job else {
            return;
        };
        match result {
            Ok(registration) if is_unregister => {
                promise.resolve_native(cx, &registration.is_some());
            },
            Ok(Some(registration)) => {
                let registration = self
                    .global()
                    .service_worker_registration(cx, &registration);
                promise.resolve_native(cx, &registration);
            },
            Ok(None) => promise.reject_error(cx, job_error(JobError::TypeError)),
            Err(error) => promise.reject_error(cx, job_error(error)),
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#schedule-job>
    pub(crate) fn schedule(
        &self,
        cx: &mut JSContext,
        job_type: JobType,
        scope_url: ServoUrl,
        script_url: ServoUrl,
        promise: &RootedPromise,
    ) {
        let global = self.global();
        let Some(origin) = global.obtain_storage_key() else {
            return promise.reject_error(cx, Error::Security(None));
        };
        let token = self.next_token.get();
        self.next_token.set(token + 1);
        let is_unregister = matches!(job_type, JobType::Unregister);
        let job = Job {
            job_type,
            scope_url,
            script_url,
            token,
            client: self.get_or_setup_callback(),
        };
        if global
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::ServiceWorkerJob(job, origin))
            .is_err()
        {
            return promise.reject_error(cx, job_error(JobError::TypeError));
        }
        self.jobs.borrow_mut().push(PendingJob {
            token,
            is_unregister,
            promise: promise.to_traced(),
        });
    }

    /// Asks the network for the registrations of the origin.
    fn look_up(&self, lookup: Lookup) {
        let global = self.global();
        if self.lookup_callback.borrow().is_none() {
            let container = Trusted::new(self);
            let task_source = global
                .task_manager()
                .dom_manipulation_task_source()
                .to_sendable();
            let callback = GenericCallback::new(move |found| {
                let container = container.clone();
                let found: Vec<WorkerRegistration> = found.unwrap_or_default();
                task_source.queue(task!(registrations_of_service_workers: move |cx| {
                    container.root().handle_found(cx, found);
                }));
            })
            .expect("Could not create callback");
            *self.lookup_callback.borrow_mut() = Some(callback);
        }
        let callback = self.lookup_callback.borrow().clone();
        if let Some(callback) = callback {
            self.lookups.borrow_mut().push_back(lookup);
            let _ = global
                .resource_threads()
                .send(CoreResourceMsg::ServiceWorker(WorkerRegistryMsg::Of(
                    global.origin().immutable().clone(),
                    callback,
                )));
        }
    }

    fn handle_found(&self, cx: &mut JSContext, found: Vec<WorkerRegistration>) {
        let global = self.global();
        let (url, promise) = {
            let lookup = self.lookups.borrow_mut().pop_front();
            match lookup {
                Some(Lookup::One(url, promise)) => (Some(url), promise.root(cx)),
                Some(Lookup::All(promise)) => (None, promise.root(cx)),
                Some(Lookup::Ready) => return self.check_ready(cx, &found),
                None => return,
            }
        };
        match url {
            Some(url) => match WorkerRegistration::matching(&found, &url) {
                Some(registration) => {
                    let registration = global.service_worker_registration(cx, registration);
                    promise.resolve_native(cx, &registration);
                },
                None => promise.resolve_native(cx, &()),
            },
            None => {
                let registrations: Vec<_> = found
                    .iter()
                    .map(|registration| global.service_worker_registration(cx, registration))
                    .collect();
                promise.resolve_native(cx, &registrations);
            },
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#navigator-service-worker-ready>
    fn check_ready(&self, cx: &mut JSContext, registrations: &[WorkerRegistration]) {
        if self.is_ready.get() {
            return;
        }
        let promise = match self.ready.borrow().as_ref() {
            Some(promise) => promise.root(cx),
            None => return,
        };
        let global = self.global();
        let registration = WorkerRegistration::matching(registrations, &global.creation_url())
            .filter(|registration| registration.active.is_some());
        if let Some(registration) = registration {
            self.is_ready.set(true);
            let registration = global.service_worker_registration(cx, registration);
            promise.resolve_native(cx, &registration);
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-client-postmessage-message-options>
    fn dispatch_message(&self, cx: &mut JSContext, (data, worker, script_url): Message) {
        let global = self.global();
        let source = global.service_worker_with_id(cx, worker, &script_url);
        let source = WindowProxyOrMessagePortOrServiceWorker::ServiceWorker(source);
        let origin = DOMString::from(
            global
                .origin()
                .immutable()
                .ascii_serialization()
                .into_owned(),
        );
        rooted!(&in(cx) let mut message = UndefinedValue());
        let (name, ports) = match structuredclone::read(cx, &global, data, message.handle_mut()) {
            Ok(ports) => ("message", ports),
            Err(_) => ("messageerror", vec![]),
        };
        let event = MessageEvent::new(
            cx,
            &global,
            Atom::from(name),
            false,
            false,
            message.handle(),
            origin,
            Some(&source),
            DOMString::new(),
            ports,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-startmessages>
    pub(crate) fn start_messages(&self) {
        if self.takes_messages.replace(true) {
            return;
        }
        let messages = std::mem::take(&mut *self.messages.borrow_mut());
        for message in messages {
            let container = Trusted::new(self);
            self.global()
                .task_manager()
                .dom_manipulation_task_source()
                .queue(task!(queued_message_of_service_worker: move |cx| {
                    container.root().dispatch_message(cx, message);
                }));
        }
    }

    /// The URL of a parameter without its fragment, if a service worker can have it.
    fn parse(&self, url: &str) -> Result<ServoUrl, Error> {
        let global = self.global();
        let mut url = global
            .api_base_url()
            .join(url)
            .map_err(|_| Error::Type(c"Invalid URL".to_owned()))?;
        url.set_fragment(None);
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Type(c"Only http and https are allowed".to_owned()));
        }
        let path = url.path().to_ascii_lowercase();
        if path.contains("%2f") || path.contains("%5c") {
            return Err(Error::Type(c"URL contains forbidden characters".to_owned()));
        }
        if url.origin() != *global.origin().immutable() {
            return Err(Error::Security(Some(
                "The URL belongs to another origin".to_owned(),
            )));
        }
        Ok(url)
    }
}

impl ServiceWorkerContainerMethods<crate::DomTypeHolder> for ServiceWorkerContainer {
    /// <https://w3c.github.io/ServiceWorker/#service-worker-container-controller-attribute>
    fn GetController(&self, cx: &mut JSContext) -> Option<DomRoot<ServiceWorker>> {
        if !self.knows_controller.replace(true) {
            let global = self.global();
            let (sender, receiver) = generic_channel::channel()?;
            let question = WorkerRegistryMsg::ControllerOf(global.pipeline_id(), sender);
            let _ = global
                .resource_threads()
                .send(CoreResourceMsg::ServiceWorker(question));
            let worker = receiver
                .recv()
                .ok()
                .flatten()
                .and_then(|registration| registration.active)
                .map(|worker| global.service_worker(cx, &worker));
            self.controller.set(worker.as_deref());
        }
        self.controller.get()
    }

    /// <https://w3c.github.io/ServiceWorker/#navigator-service-worker-ready>
    fn Ready(&self, cx: &mut JSContext) -> RootedPromise {
        let known = self.ready.borrow().as_ref().map(|promise| promise.root(cx));
        if let Some(promise) = known {
            return promise;
        }
        let promise = Promise::new(cx, &self.global());
        *self.ready.borrow_mut() = Some(promise.to_traced());
        self.look_up(Lookup::Ready);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-register> - A
    /// and <https://w3c.github.io/ServiceWorker/#start-register> - B
    fn Register(
        &self,
        realm: &mut CurrentRealm,
        script_url: USVString,
        options: &RegistrationOptions,
    ) -> RootedPromise {
        let promise = Promise::new_in_realm(realm);
        if options.type_ == WorkerType::Module {
            let error = c"Service workers of type module are not supported".to_owned();
            promise.reject_error(realm, Error::Type(error));
            return promise;
        }
        let urls = self.parse(&script_url.0).and_then(|script_url| {
            let scope_url = match &options.scope {
                Some(scope) => self.parse(&scope.0)?,
                None => {
                    let mut scope = script_url
                        .join("./")
                        .map_err(|_| Error::Type(c"Invalid scope".to_owned()))?;
                    scope.set_fragment(None);
                    scope
                },
            };
            Ok((scope_url, script_url))
        });
        match urls {
            Ok((scope_url, script_url)) => {
                self.schedule(realm, JobType::Register, scope_url, script_url, &promise);
            },
            Err(error) => promise.reject_error(realm, error),
        }
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#navigator-service-worker-getRegistration>
    fn GetRegistration(&self, realm: &mut CurrentRealm, client_url: USVString) -> RootedPromise {
        let promise = Promise::new_in_realm(realm);
        let global = self.global();
        // Steps 3 to 5
        let Ok(mut client_url) = global.api_base_url().join(&client_url.0) else {
            promise.reject_error(realm, Error::Type(c"Failed to parse clientURL".to_owned()));
            return promise;
        };
        client_url.set_fragment(None);
        // Step 6
        if client_url.origin() != *global.origin().immutable() {
            promise.reject_error(realm, Error::Security(None));
            return promise;
        }
        self.look_up(Lookup::One(client_url, promise.to_traced()));
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#navigator-service-worker-getRegistrations>
    fn GetRegistrations(&self, cx: &mut JSContext) -> RootedPromise {
        let promise = Promise::new(cx, &self.global());
        self.look_up(Lookup::All(promise.to_traced()));
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-startmessages>
    fn StartMessages(&self) {
        self.start_messages();
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-onmessage>
    fn GetOnmessage(&self, cx: &mut JSContext) -> Option<RootedCallback<EventHandlerNonNull>> {
        self.upcast::<EventTarget>()
            .get_event_handler_common(cx, "message")
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-onmessage>
    fn SetOnmessage(
        &self,
        cx: &mut JSContext,
        listener: Option<RootedCallback<EventHandlerNonNull>>,
    ) {
        self.upcast::<EventTarget>()
            .set_event_handler_common(cx, "message", listener);
        self.start_messages();
    }

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-oncontrollerchange>
    event_handler!(
        controllerchange,
        GetOncontrollerchange,
        SetOncontrollerchange
    );

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-onmessageerror>
    event_handler!(messageerror, GetOnmessageerror, SetOnmessageerror);
}
