/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::codegen::GenericBindings::WindowClientBinding::WindowClientMethods;
use script_bindings::reflector::reflect_dom_object;
use script_bindings::root::DomRoot;
use script_bindings::str::USVString;
use servo_base::generic_channel::GenericSender;
use servo_base::id::ServiceWorkerId;
use servo_constellation_traits::{ServiceWorkerClient, ServiceWorkerMsg};

use crate::dom::bindings::error::Error;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::client::Client;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promise::{Promise, RootedPromise};

#[dom_struct]
pub(crate) struct WindowClient {
    client: Client,
}

impl WindowClient {
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        manager: GenericSender<ServiceWorkerMsg>,
        worker: ServiceWorkerId,
        page: ServiceWorkerClient,
    ) -> DomRoot<WindowClient> {
        reflect_dom_object(
            cx,
            Box::new(WindowClient {
                client: Client::new_inherited(manager, worker, page),
            }),
            global,
        )
    }
}

impl WindowClientMethods<crate::DomTypeHolder> for WindowClient {
    /// <https://w3c.github.io/ServiceWorker/#dom-windowclient-focus>
    fn Focus(&self, cx: &mut JSContext) -> RootedPromise {
        // Only an event that the user caused may focus a page, and there is no such event.
        let promise = Promise::new(cx, &self.global());
        promise.reject_error(cx, Error::InvalidAccess(None));
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-windowclient-navigate>
    fn Navigate(&self, cx: &mut JSContext, _url: USVString) -> RootedPromise {
        // TODO: Implement
        let promise = Promise::new(cx, &self.global());
        promise.reject_error(cx, Error::Type(c"navigate() is not supported".to_owned()));
        promise
    }
}
