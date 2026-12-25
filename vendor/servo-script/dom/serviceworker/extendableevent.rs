/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::{HandleObject, HandleValue};
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_constellation_traits::ServiceWorkerEvent;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::EventBinding::EventMethods;
use crate::dom::bindings::codegen::Bindings::ExtendableEventBinding::{
    ExtendableEventInit, ExtendableEventMethods,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::event::Event;
use crate::dom::promise::Promise;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;

// https://w3c.github.io/ServiceWorker/#extendable-event
#[dom_struct]
pub(crate) struct ExtendableEvent {
    event: Event,
    /// <https://w3c.github.io/ServiceWorker/#extendableevent-pending-promises-count>
    /// The dispatch counts as well.
    pending: Cell<u32>,
    is_dispatching: Cell<bool>,
    /// Whether one of the promises was rejected.
    has_failed: Cell<bool>,
    /// What the manager is told at the end.
    #[no_trace]
    #[ignore_malloc_size_of = "small"]
    kind: Cell<ServiceWorkerEvent>,
}

impl ExtendableEvent {
    pub(crate) fn new_inherited() -> ExtendableEvent {
        ExtendableEvent {
            event: Event::new_inherited(),
            pending: Cell::new(0),
            is_dispatching: Cell::new(false),
            has_failed: Cell::new(false),
            kind: Cell::new(ServiceWorkerEvent::Other),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        type_: Atom,
        bubbles: bool,
        cancelable: bool,
    ) -> DomRoot<ExtendableEvent> {
        Self::new_with_proto(cx, worker, None, type_, bubbles, cancelable)
    }

    fn new_with_proto(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: Atom,
        bubbles: bool,
        cancelable: bool,
    ) -> DomRoot<ExtendableEvent> {
        let ev = reflect_dom_object_with_proto(
            cx,
            Box::new(ExtendableEvent::new_inherited()),
            worker,
            proto,
        );
        {
            let event = ev.upcast::<Event>();
            event.init_event(type_, bubbles, cancelable);
        }
        ev
    }

    pub(crate) fn is_dispatching(&self) -> bool {
        self.is_dispatching.get()
    }

    /// Fires the event. The manager hears as soon as everything that it waits for is done.
    pub(crate) fn run(
        &self,
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        kind: ServiceWorkerEvent,
    ) {
        self.kind.set(kind);
        self.hold();
        self.is_dispatching.set(true);
        self.event.fire(cx, worker.upcast());
        self.is_dispatching.set(false);
        self.release(cx, true);
    }

    pub(crate) fn run_as_other(&self, cx: &mut JSContext, worker: &ServiceWorkerGlobalScope) {
        self.run(cx, worker, ServiceWorkerEvent::Other);
    }

    pub(crate) fn hold(&self) {
        self.pending.set(self.pending.get() + 1);
    }

    pub(crate) fn release(&self, cx: &mut JSContext, succeeded: bool) {
        if !succeeded {
            self.has_failed.set(true);
        }
        self.pending.set(self.pending.get() - 1);
        if self.pending.get() == 0 &&
            let Some(worker) = self.global().downcast::<ServiceWorkerGlobalScope>()
        {
            worker.event_done(cx, self.kind.get(), !self.has_failed.get());
        }
    }

    /// Releases the event in a task, so that the reactions of script to the same promise come
    /// first and can still extend it.
    fn release_later(&self, succeeded: bool) {
        let event = Trusted::new(self);
        self.global()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task!(release_extendable_event: move |cx| {
                event.root().release(cx, succeeded);
            }));
    }
}

impl ExtendableEventMethods<crate::DomTypeHolder> for ExtendableEvent {
    /// <https://w3c.github.io/ServiceWorker/#dom-extendableevent-extendableevent>
    fn Constructor(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &ExtendableEventInit,
    ) -> Fallible<DomRoot<ExtendableEvent>> {
        Ok(ExtendableEvent::new_with_proto(
            cx,
            worker,
            proto,
            Atom::from(type_),
            init.parent.bubbles,
            init.parent.cancelable,
        ))
    }

    /// <https://w3c.github.io/ServiceWorker/#wait-until-method>
    fn WaitUntil(&self, cx: &mut JSContext, value: HandleValue) -> ErrorResult {
        // Steps 1 and 2 of <https://w3c.github.io/ServiceWorker/#extendableevent-add-lifetime-promise>
        if self.pending.get() == 0 {
            return Err(Error::InvalidState(None));
        }
        self.hold();
        let global = self.global();
        let promise = Promise::resolve_or_wrap_promise(cx, value, &global);
        let event = Trusted::new(self);
        let failed = event.clone();
        promise.react(
            cx,
            &global,
            Box::new(move |_, _| event.root().release_later(true)),
            Box::new(move |_, _| failed.root().release_later(false)),
        );
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.event.IsTrusted()
    }
}
