/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::{HandleObject, HandleValue};
use net_traits::service_worker::{WorkerAnswer, WorkerFetch};
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_base::generic_channel::GenericCallback;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::EventBinding::EventMethods;
use crate::dom::bindings::codegen::Bindings::FetchEventBinding::{
    FetchEventInit, FetchEventMethods,
};
use crate::dom::bindings::codegen::Bindings::ResponseBinding::{ResponseMethods, ResponseType};
use crate::dom::bindings::conversions::root_from_handlevalue;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::event::Event;
use crate::dom::extendableevent::ExtendableEvent;
use crate::dom::fetch::request::Request;
use crate::dom::fetch::response::Response;
use crate::dom::globalscope::GlobalScope;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;
use crate::dom::stream::readablestream::{
    ReadableStream, get_read_promise_bytes, get_read_promise_done,
};
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::fetch::body::BodyMixin;

/// <https://w3c.github.io/ServiceWorker/#fetchevent>
#[dom_struct]
pub(crate) struct FetchEvent {
    event: ExtendableEvent,
    request: Dom<Request>,
    client_id: TracedDOMString,
    resulting_client_id: TracedDOMString,
    /// Navigation preload is not supported, so this is `undefined` at once.
    preload_response: TracedPromise,
    handled: TracedPromise,
    /// <https://w3c.github.io/ServiceWorker/#fetchevent-respond-with-entered-flag>
    responded: Cell<bool>,
    /// Where the network waits. `None` for an event made by script.
    #[no_trace]
    answer: Option<GenericCallback<WorkerAnswer>>,
}

impl FetchEvent {
    #[expect(clippy::too_many_arguments)]
    fn new(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: Atom,
        (bubbles, cancelable): (bool, bool),
        request: &Request,
        client_id: DOMString,
        resulting_client_id: DOMString,
        answer: Option<GenericCallback<WorkerAnswer>>,
    ) -> DomRoot<FetchEvent> {
        let global = worker.upcast::<GlobalScope>();
        let preload_response = Promise::new_resolved(cx, global, ());
        let handled = Promise::new(cx, global);
        // Nobody has to care whether the answer failed.
        handled.set_promise_is_handled(cx);
        let event = reflect_dom_object_with_proto(
            cx,
            Box::new(FetchEvent {
                event: ExtendableEvent::new_inherited(),
                request: Dom::from_ref(request),
                client_id: client_id.traced(),
                resulting_client_id: resulting_client_id.traced(),
                preload_response: preload_response.to_traced(),
                handled: handled.to_traced(),
                responded: Cell::new(false),
                answer,
            }),
            worker,
            proto,
        );
        event
            .upcast::<Event>()
            .init_event(type_, bubbles, cancelable);
        event
    }

    /// Step 25 and following of <https://w3c.github.io/ServiceWorker/#handle-fetch>
    pub(crate) fn handle(cx: &mut JSContext, worker: &ServiceWorkerGlobalScope, fetch: WorkerFetch) {
        let is_navigation = fetch.is_navigation();
        let WorkerFetch {
            request,
            client,
            answer,
            ..
        } = fetch;
        let request = Request::from_worker_request(cx, worker.upcast(), request);
        let client = client
            .map(|client| DOMString::from(client.to_string()))
            .unwrap_or_default();
        let (client_id, resulting_client_id) = if is_navigation {
            (DOMString::new(), client)
        } else {
            (client, DOMString::new())
        };
        let event = FetchEvent::new(
            cx,
            worker,
            None,
            Atom::from("fetch"),
            (false, true),
            &request,
            client_id,
            resulting_client_id,
            Some(answer),
        );
        // The answer below comes before the end of the event.
        event.event.hold();
        event.event.run_as_other(cx, worker);
        if !event.responded.get() {
            if event.upcast::<Event>().DefaultPrevented() {
                event.finish(cx, WorkerAnswer::Error);
            } else {
                event.finish(cx, WorkerAnswer::NotHandled);
            }
        }
    }

    /// Whether the network still waits.
    fn send(&self, answer: WorkerAnswer) -> bool {
        self.answer
            .as_ref()
            .is_some_and(|callback| callback.send(answer).is_ok())
    }

    /// Sends the last part of the answer.
    fn finish(&self, cx: &mut JSContext, answer: WorkerAnswer) {
        let failed = matches!(answer, WorkerAnswer::Error);
        self.send(answer);
        if failed {
            self.handled
                .reject_error(cx, Error::Type(c"The request was not answered".to_owned()));
        } else {
            self.handled.resolve_native(cx, &());
        }
        self.event.release(cx, true);
    }

    /// Step 10 of <https://w3c.github.io/ServiceWorker/#fetch-event-respondwith>
    fn answer_with(&self, cx: &mut JSContext, value: HandleValue) {
        let response = root_from_handlevalue::<Response>(cx, value).ok();
        let Some(response) = response else {
            error!("respondWith() got something else than a response");
            return self.finish(cx, WorkerAnswer::Error);
        };
        if response.Type() == ResponseType::Error || response.is_unusable() {
            return self.finish(cx, WorkerAnswer::Error);
        }
        let head = Box::new(response.to_worker_response(cx));
        if !self.send(WorkerAnswer::Head(head)) {
            return self.finish(cx, WorkerAnswer::End);
        }
        let Some(body) = response.internal_body() else {
            return self.finish(cx, WorkerAnswer::End);
        };
        if let Some(bytes) = body.get_in_memory_bytes(cx) {
            body.set_is_disturbed(true);
            self.send(WorkerAnswer::Chunk(bytes.to_vec()));
            return self.finish(cx, WorkerAnswer::End);
        }
        if body.acquire_default_reader(cx).is_err() {
            return self.finish(cx, WorkerAnswer::Error);
        }
        self.send_chunks(cx, &body);
    }

    /// Reads and sends the rest of the body.
    fn send_chunks(&self, cx: &mut JSContext, body: &ReadableStream) {
        let chunk = body.read_a_chunk(cx);
        let event = Trusted::new(self);
        let stream = Trusted::new(body);
        let failed = (event.clone(), stream.clone());
        chunk.react(
            cx,
            &self.global(),
            Box::new(move |cx, value| {
                let event = event.root();
                let stream = stream.root();
                let last = match get_read_promise_done(cx, &value) {
                    Ok(true) => WorkerAnswer::End,
                    Ok(false) => match get_read_promise_bytes(cx, &value) {
                        Ok(bytes) => {
                            if event.send(WorkerAnswer::Chunk(bytes)) {
                                return event.send_chunks(cx, &stream);
                            }
                            // The page is gone.
                            WorkerAnswer::End
                        },
                        Err(_) => WorkerAnswer::Error,
                    },
                    Err(_) => WorkerAnswer::Error,
                };
                stream.stop_reading(cx);
                event.finish(cx, last);
            }),
            Box::new(move |cx, _| {
                let (event, stream) = &failed;
                stream.root().stop_reading(cx);
                event.root().finish(cx, WorkerAnswer::Error);
            }),
        );
    }
}

impl FetchEventMethods<crate::DomTypeHolder> for FetchEvent {
    /// <https://w3c.github.io/ServiceWorker/#dom-fetchevent-fetchevent>
    fn Constructor(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &FetchEventInit,
    ) -> Fallible<DomRoot<FetchEvent>> {
        Ok(FetchEvent::new(
            cx,
            worker,
            proto,
            Atom::from(type_),
            (init.parent.parent.bubbles, init.parent.parent.cancelable),
            &init.request,
            init.clientId.clone(),
            init.resultingClientId.clone(),
            None,
        ))
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-request>
    fn Request(&self) -> DomRoot<Request> {
        DomRoot::from_ref(&*self.request)
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-preloadresponse>
    fn PreloadResponse(&self, cx: &JSContext) -> RootedPromise {
        self.preload_response.root(cx)
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-clientid>
    fn ClientId(&self) -> DOMString {
        self.client_id.clone().root()
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-resultingclientid>
    fn ResultingClientId(&self) -> DOMString {
        self.resulting_client_id.clone().root()
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-handled>
    fn Handled(&self, cx: &JSContext) -> RootedPromise {
        self.handled.root(cx)
    }

    /// <https://w3c.github.io/ServiceWorker/#fetch-event-respondwith>
    fn RespondWith(&self, cx: &mut JSContext, response: HandleValue) -> ErrorResult {
        // Steps 2 and 3
        if !self.event.is_dispatching() || self.responded.get() || self.answer.is_none() {
            return Err(Error::InvalidState(None));
        }
        // Steps 5 to 7
        self.upcast::<Event>().StopImmediatePropagation();
        self.responded.set(true);

        let global = self.global();
        let promise = Promise::resolve_or_wrap_promise(cx, response, &global);
        let event = Trusted::new(self);
        let failed = event.clone();
        promise.react(
            cx,
            &global,
            Box::new(move |cx, value| event.root().answer_with(cx, value)),
            Box::new(move |cx, _| failed.root().finish(cx, WorkerAnswer::Error)),
        );
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.upcast::<Event>().IsTrusted()
    }
}
