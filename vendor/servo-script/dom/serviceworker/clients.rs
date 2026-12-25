/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use servo_base::generic_channel::GenericSender;
use servo_base::id::ServiceWorkerId;
use servo_constellation_traits::{ServiceWorkerClient, ServiceWorkerMsg};

use crate::dom::bindings::codegen::Bindings::ClientsBinding::{
    ClientQueryOptions, ClientType, ClientsMethods,
};
use crate::dom::bindings::error::Error;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::client::Client;
use crate::dom::globalscope::GlobalScope;
use crate::dom::windowclient::WindowClient;
use crate::dom::{Promise, RootedPromise, TracedPromise};

/// What a promise waits for.
#[derive(MallocSizeOf)]
enum Question {
    /// `matchAll()`
    All,
    /// `get()` with this id
    One(String),
    /// `claim()`
    Claim,
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct Pending {
    token: u64,
    #[no_trace]
    question: Question,
    promise: TracedPromise,
}

/// <https://w3c.github.io/ServiceWorker/#clients>
#[dom_struct]
pub(crate) struct Clients {
    reflector_: Reflector,
    #[no_trace]
    manager: GenericSender<ServiceWorkerMsg>,
    #[no_trace]
    worker: ServiceWorkerId,
    next_token: Cell<u64>,
    pending: RefCell<Vec<Pending>>,
}

impl Clients {
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        manager: GenericSender<ServiceWorkerMsg>,
        worker: ServiceWorkerId,
    ) -> DomRoot<Clients> {
        reflect_dom_object(
            cx,
            Box::new(Clients {
                reflector_: Reflector::new(),
                manager,
                worker,
                next_token: Cell::new(0),
                pending: Default::default(),
            }),
            global,
        )
    }

    /// Asks the manager, which answers with the same token.
    fn ask(
        &self,
        cx: &mut JSContext,
        question: Question,
        message: impl FnOnce(u64) -> ServiceWorkerMsg,
    ) -> RootedPromise {
        let promise = Promise::new(cx, &self.global());
        let token = self.next_token.get();
        self.next_token.set(token + 1);
        if self.manager.send(message(token)).is_err() {
            promise.reject_error(cx, Error::InvalidState(None));
            return promise;
        }
        self.pending.borrow_mut().push(Pending {
            token,
            question,
            promise: promise.to_traced(),
        });
        promise
    }

    fn take(&self, cx: &JSContext, token: u64) -> Option<(Question, RootedPromise)> {
        let mut pending = self.pending.borrow_mut();
        let index = pending.iter().position(|pending| pending.token == token)?;
        let found = pending.swap_remove(index);
        Some((found.question, found.promise.root(cx)))
    }

    pub(crate) fn found(&self, cx: &mut JSContext, token: u64, found: Vec<ServiceWorkerClient>) {
        let Some((question, promise)) = self.take(cx, token) else {
            return;
        };
        let global = self.global();
        let mut create = |client| {
            WindowClient::new(cx, &global, self.manager.clone(), self.worker, client)
        };
        match question {
            Question::One(id) => {
                let client = found
                    .into_iter()
                    .find(|client| client.id.to_string() == id)
                    .map(&mut create);
                match client {
                    Some(client) => promise.resolve_native(cx, &client),
                    None => promise.resolve_native(cx, &()),
                }
            },
            Question::All | Question::Claim => {
                let clients: Vec<_> = found.into_iter().map(create).collect();
                promise.resolve_native(cx, &clients);
            },
        }
    }

    pub(crate) fn claimed(&self, cx: &mut JSContext, token: u64, done: bool) {
        let Some((_, promise)) = self.take(cx, token) else {
            return;
        };
        if done {
            promise.resolve_native(cx, &());
        } else {
            promise.reject_error(
                cx,
                Error::InvalidState(Some("The service worker is not active".to_owned())),
            );
        }
    }
}

impl ClientsMethods<crate::DomTypeHolder> for Clients {
    /// <https://w3c.github.io/ServiceWorker/#clients-get>
    fn Get(&self, cx: &mut JSContext, id: DOMString) -> RootedPromise {
        let worker = self.worker;
        self.ask(cx, Question::One(id.to_string()), move |token| {
            ServiceWorkerMsg::MatchClients {
                worker,
                token,
                include_uncontrolled: true,
            }
        })
    }

    /// <https://w3c.github.io/ServiceWorker/#clients-matchall>
    fn MatchAll(&self, cx: &mut JSContext, options: &ClientQueryOptions) -> RootedPromise {
        if !matches!(options.type_, ClientType::Window | ClientType::All) {
            // Workers are not listed.
            let promise = Promise::new(cx, &self.global());
            promise.resolve_native(cx, &Vec::<DomRoot<Client>>::new());
            return promise;
        }
        let worker = self.worker;
        let include_uncontrolled = options.includeUncontrolled;
        self.ask(cx, Question::All, move |token| {
            ServiceWorkerMsg::MatchClients {
                worker,
                token,
                include_uncontrolled,
            }
        })
    }

    /// <https://w3c.github.io/ServiceWorker/#clients-openwindow>
    fn OpenWindow(&self, cx: &mut JSContext, _url: USVString) -> RootedPromise {
        // Only an event that the user caused may open a window, and there is no such event.
        let promise = Promise::new(cx, &self.global());
        promise.reject_error(cx, Error::InvalidAccess(None));
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#clients-claim>
    fn Claim(&self, cx: &mut JSContext) -> RootedPromise {
        let worker = self.worker;
        self.ask(cx, Question::Claim, move |token| {
            ServiceWorkerMsg::Claim(worker, token)
        })
    }
}
