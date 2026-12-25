/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::realm::CurrentRealm;
use js::rust::HandleValue;
use malloc_size_of::MallocSizeOf;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::trace::JSTraceable;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promise::Promise;
use crate::realms::enter_auto_realm;

/// Types that implement the `Callback` trait follow the same rooting requirements
/// as types that use the `#[dom_struct]` attribute.
/// Prefer storing `Dom<T>` members inside them instead of `DomRoot<T>`
/// to minimize redundant work by the garbage collector.
pub(crate) trait Callback: JSTraceable + MallocSizeOf {
    fn callback(&self, cx: &mut CurrentRealm, v: HandleValue);
}

#[dom_struct]
pub(crate) struct PromiseNativeHandler {
    reflector: Reflector,
    resolve: Option<Box<dyn Callback>>,
    reject: Option<Box<dyn Callback>>,
}

impl PromiseNativeHandler {
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        resolve: Option<Box<dyn Callback>>,
        reject: Option<Box<dyn Callback>>,
    ) -> DomRoot<PromiseNativeHandler> {
        reflect_dom_object(
            cx,
            Box::new(PromiseNativeHandler {
                reflector: Reflector::new(),
                resolve,
                reject,
            }),
            global,
        )
    }

    fn callback(callback: &Option<Box<dyn Callback>>, cx: &mut CurrentRealm, v: HandleValue) {
        if let Some(ref callback) = *callback {
            callback.callback(cx, v)
        }
    }

    pub(crate) fn resolved_callback(&self, cx: &mut CurrentRealm, v: HandleValue) {
        PromiseNativeHandler::callback(&self.resolve, cx, v)
    }

    pub(crate) fn rejected_callback(&self, cx: &mut CurrentRealm, v: HandleValue) {
        PromiseNativeHandler::callback(&self.reject, cx, v)
    }
}

type Reaction = Box<dyn Fn(&mut CurrentRealm, HandleValue)>;

/// A [`Callback`] made of a closure, which must not own anything that only the garbage collector
/// can see: it has to use `Trusted` for DOM objects.
#[derive(JSTraceable, MallocSizeOf)]
struct ClosureCallback(
    #[no_trace]
    #[ignore_malloc_size_of = "closures cannot be measured"]
    Reaction,
);

impl Callback for ClosureCallback {
    fn callback(&self, cx: &mut CurrentRealm, v: HandleValue) {
        (self.0)(cx, v)
    }
}

impl Promise {
    /// Calls one of the closures as soon as the promise is settled.
    pub(crate) fn react(
        &self,
        cx: &mut JSContext,
        global: &GlobalScope,
        resolved: Reaction,
        rejected: Reaction,
    ) {
        let handler = PromiseNativeHandler::new(
            cx,
            global,
            Some(Box::new(ClosureCallback(resolved))),
            Some(Box::new(ClosureCallback(rejected))),
        );
        let mut realm = enter_auto_realm(cx, global);
        self.append_native_handler(&mut realm.current_realm(), &handler);
    }
}
