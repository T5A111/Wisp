/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;
use std::collections::VecDeque;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomRoot;
use servo_base::generic_channel::{GenericCallback, GenericSend};
use storage_traits::cache_storage::{
    CacheAnswer, CacheName, CacheOperation, CacheStorageThreadMessage,
};

use crate::dom::bindings::codegen::Bindings::CacheBinding::MultiCacheQueryOptions;
use crate::dom::bindings::codegen::Bindings::CacheStorageBinding::CacheStorageMethods;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::str::DOMString;
use crate::dom::fetch::request::Request;
use crate::dom::fetch::response::Response;
use crate::dom::globalscope::GlobalScope;
use crate::dom::serviceworker::cache::{Cache, query_parts};
use crate::dom::{Promise, RootedPromise, TracedPromise};

type Answer = Result<CacheAnswer, String>;

/// What the promise of an operation resolves to.
#[derive(Clone, Debug, MallocSizeOf, PartialEq)]
pub(crate) enum Expected {
    /// Whether something was there.
    Found,
    /// The cache with this name.
    Cache(String),
    Names,
    /// One response or `undefined`.
    First,
    All,
    Requests,
    Nothing,
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct Pending {
    promise: TracedPromise,
    #[no_trace]
    expected: Expected,
}

/// <https://w3c.github.io/ServiceWorker/#cachestorage>
#[dom_struct]
pub(crate) struct CacheStorage {
    reflector_: Reflector,

    #[no_trace]
    callback: RefCell<Option<GenericCallback<Answer>>>,

    /// The operations at the backend, which answers them in this order.
    pending: RefCell<VecDeque<Pending>>,
}

impl CacheStorage {
    fn new_inherited() -> CacheStorage {
        CacheStorage {
            reflector_: Reflector::new(),
            callback: Default::default(),
            pending: Default::default(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<CacheStorage> {
        reflect_dom_object(cx, Box::new(CacheStorage::new_inherited()), global)
    }

    /// Setup the callback to the backend service, if this hasn't been done already.
    fn get_or_setup_callback(&self) -> GenericCallback<Answer> {
        if let Some(callback) = self.callback.borrow().as_ref() {
            return callback.clone();
        }

        let storage = Trusted::new(self);
        let task_source = self
            .global()
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let callback = GenericCallback::new(move |answer| {
            let storage = storage.clone();
            let answer: Answer =
                answer.unwrap_or_else(|_| Err("No answer of the cache storage".to_owned()));
            task_source.queue(task!(answer_of_cache_storage: move |cx| {
                storage.root().handle_answer(cx, answer);
            }));
        })
        .expect("Could not create CacheStorage callback");

        *self.callback.borrow_mut() = Some(callback.clone());
        callback
    }

    /// Sends an operation to the backend, whose answer settles the promise.
    pub(crate) fn run(
        &self,
        cx: &mut JSContext,
        promise: &RootedPromise,
        operation: CacheOperation,
        expected: Expected,
    ) {
        let global = self.global();
        // Storage for an opaque origin does not exist.
        let Some(origin) = global.obtain_storage_key() else {
            promise.reject_error(cx, Error::Security(None));
            return;
        };
        let message = CacheStorageThreadMessage::Run {
            origin,
            operation,
            callback: self.get_or_setup_callback(),
        };
        if global.storage_threads().send(message).is_err() {
            promise.reject_error(
                cx,
                Error::Operation(Some("The cache storage does not run".to_string())),
            );
            return;
        }
        self.pending.borrow_mut().push_back(Pending {
            promise: promise.to_traced(),
            expected,
        });
    }

    fn handle_answer(&self, cx: &mut JSContext, answer: Answer) {
        let pending = self
            .pending
            .borrow_mut()
            .pop_front()
            .map(|pending| (pending.promise.root(cx), pending.expected));
        let Some((promise, expected)) = pending else {
            return error!("An answer of the cache storage that nobody waits for");
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => return promise.reject_error(cx, Error::Operation(Some(error))),
        };
        let global = self.global();
        match (expected, answer) {
            (Expected::Cache(name), _) => {
                let cache = Cache::new(cx, &global, self, DOMString::from(name));
                promise.resolve_native(cx, &cache);
            },
            (Expected::Nothing, _) => promise.resolve_native(cx, &()),
            (Expected::Found, CacheAnswer::Found(found)) => promise.resolve_native(cx, &found),
            (Expected::Names, CacheAnswer::Names(names)) => promise.resolve_native(cx, &names),
            (Expected::First, CacheAnswer::Responses(responses)) => {
                match responses.into_iter().next() {
                    Some(response) => {
                        let response = Response::from_stored(cx, &global, response);
                        promise.resolve_native(cx, &response);
                    },
                    None => promise.resolve_native(cx, &()),
                }
            },
            (Expected::All, CacheAnswer::Responses(responses)) => {
                let responses: Vec<_> = responses
                    .into_iter()
                    .map(|response| Response::from_stored(cx, &global, response))
                    .collect();
                promise.resolve_native(cx, &responses);
            },
            (Expected::Requests, CacheAnswer::Requests(requests)) => {
                let requests: Vec<_> = requests
                    .iter()
                    .filter_map(|request| Request::from_stored(cx, &global, request))
                    .collect();
                promise.resolve_native(cx, &requests);
            },
            (expected, answer) => {
                error!("The cache storage answered {answer:?} instead of {expected:?}");
                promise.reject_error(cx, Error::Operation(None));
            },
        }
    }

    fn run_with_name(
        &self,
        cx: &mut JSContext,
        operation: CacheOperation,
        expected: Expected,
    ) -> RootedPromise {
        let promise = Promise::new(cx, &self.global());
        self.run(cx, &promise, operation, expected);
        promise
    }
}

impl CacheStorageMethods<crate::DomTypeHolder> for CacheStorage {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn Match(
        &self,
        cx: &mut JSContext,
        request: RequestOrUSVString,
        options: &MultiCacheQueryOptions,
    ) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        match query_parts(cx, &global, request, &options.parent) {
            Ok(Some((request, query))) => {
                let operation = CacheOperation::Match {
                    cache: options
                        .cacheName
                        .as_ref()
                        .map(|name| CacheName::Page(name.to_string())),
                    request: Some(request),
                    query,
                    only_first: true,
                };
                self.run(cx, &promise, operation, Expected::First);
            },
            Ok(None) => promise.resolve_native(cx, &()),
            Err(error) => promise.reject_error(cx, error),
        }
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    fn Has(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        let name = CacheName::Page(cache_name.to_string());
        self.run_with_name(cx, CacheOperation::Has(name), Expected::Found)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    fn Open(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        let name = cache_name.to_string();
        self.run_with_name(
            cx,
            CacheOperation::Open(CacheName::Page(name.clone())),
            Expected::Cache(name),
        )
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-delete>
    fn Delete(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        let name = CacheName::Page(cache_name.to_string());
        self.run_with_name(cx, CacheOperation::Delete(name), Expected::Found)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    fn Keys(&self, cx: &mut JSContext) -> RootedPromise {
        self.run_with_name(cx, CacheOperation::Names, Expected::Names)
    }
}
