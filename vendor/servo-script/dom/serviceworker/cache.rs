/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;
use std::rc::Rc;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::realm::CurrentRealm;
use net_traits::http_status::HttpStatus;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::{Dom, DomRoot};
use storage_traits::cache_storage::{
    CacheName, CacheOperation, CacheQuery, StoredRequest, StoredResponse,
};

use crate::dom::bindings::codegen::Bindings::CacheBinding::{CacheMethods, CacheQueryOptions};
use crate::dom::bindings::codegen::Bindings::RequestBinding::RequestInit;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::conversions::root_from_handlevalue;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::str::DOMString;
use crate::dom::fetch::request::Request;
use crate::dom::fetch::response::Response;
use crate::dom::globalscope::GlobalScope;
use crate::dom::serviceworker::cachestorage::{CacheStorage, Expected};
use crate::dom::{Promise, RootedPromise};
use crate::fetch::body::BodyMixin;
use crate::fetch::fetch::Fetch;

/// <https://w3c.github.io/ServiceWorker/#cache>
#[dom_struct]
pub(crate) struct Cache {
    reflector_: Reflector,

    /// The name used to identify
    /// <https://w3c.github.io/ServiceWorker/#dfn-relevant-request-response-list>
    name: TracedDOMString,

    /// The storage that opened this cache and talks to the backend for it.
    storage: Dom<CacheStorage>,
}

/// The entries of [`Cache::add_all`] while their responses arrive.
struct Batch {
    entries: Vec<Option<(StoredRequest, StoredResponse)>>,
    /// `None` after a failure.
    promise: Option<RootedPromise>,
    storage: Trusted<CacheStorage>,
    name: CacheName,
}

impl Batch {
    fn fail(&mut self, cx: &mut JSContext, error: Error) {
        if let Some(promise) = self.promise.take() {
            promise.reject_error(cx, error);
        }
    }

    fn fill(&mut self, cx: &mut JSContext, index: usize, entry: (StoredRequest, StoredResponse)) {
        self.entries[index] = Some(entry);
        if self.entries.iter().all(Option::is_some) &&
            let Some(promise) = self.promise.take()
        {
            let entries = std::mem::take(&mut self.entries)
                .into_iter()
                .flatten()
                .collect();
            let operation = CacheOperation::Put(self.name.clone(), entries);
            self.storage
                .root()
                .run(cx, &promise, operation, Expected::Nothing);
        }
    }
}

/// The [`Request`] that a parameter stands for.
pub(crate) fn request_object(
    cx: &mut JSContext,
    global: &GlobalScope,
    request: RequestOrUSVString,
) -> Fallible<DomRoot<Request>> {
    match request {
        RequestOrUSVString::Request(request) => Ok(request),
        url => Request::constructor(cx, global, None, url, &RequestInit::empty(), None),
    }
}

/// The parts of a query for the backend. `None` tells that nothing can match, as only answers to
/// `GET` are in a cache.
pub(crate) fn query_parts(
    cx: &mut JSContext,
    global: &GlobalScope,
    request: RequestOrUSVString,
    options: &CacheQueryOptions,
) -> Fallible<Option<(StoredRequest, CacheQuery)>> {
    let request = request_object(cx, global, request)?.to_stored(cx);
    let query = CacheQuery {
        ignore_search: options.ignoreSearch,
        ignore_method: options.ignoreMethod,
        ignore_vary: options.ignoreVary,
    };
    Ok((request.method == "GET" || query.ignore_method).then_some((request, query)))
}

/// Whether an entry for the request may be in a cache.
fn check_request(request: &StoredRequest) -> Fallible<()> {
    if !request.url.starts_with("http:") && !request.url.starts_with("https:") {
        return Err(Error::Type(c"Only http and https can be cached".to_owned()));
    }
    if request.method != "GET" {
        return Err(Error::Type(c"Only GET requests can be cached".to_owned()));
    }
    Ok(())
}

/// Reads the whole response and gives it to `done`.
fn store_response(
    cx: &mut JSContext,
    response: &Response,
    done: impl Fn(&mut JSContext, Result<StoredResponse, Error>) + Clone + 'static,
) {
    let Some(head) = response.to_stored_head(cx) else {
        return done(
            cx,
            Err(Error::Type(c"The response cannot be cached".to_owned())),
        );
    };
    let varies_with_all = head.headers.iter().any(|(name, value)| {
        name == "vary" && value.split(|byte| *byte == b',').any(|field| field.trim_ascii() == b"*")
    });
    if head.status == 206 || varies_with_all {
        return done(
            cx,
            Err(Error::Type(c"The response cannot be cached".to_owned())),
        );
    }
    if response.is_unusable() {
        return done(
            cx,
            Err(Error::Type(c"The body of the response is used".to_owned())),
        );
    }
    let Some(body) = response.internal_body() else {
        return done(cx, Ok(StoredResponse { head, body: vec![] }));
    };
    if let Some(bytes) = body.get_in_memory_bytes(cx) {
        body.set_is_disturbed(true);
        let body = bytes.to_vec();
        return done(cx, Ok(StoredResponse { head, body }));
    }
    let reader = match body.acquire_default_reader(cx) {
        Ok(reader) => reader,
        Err(error) => return done(cx, Err(error)),
    };
    let failed = done.clone();
    reader.read_all_bytes(
        cx,
        Rc::new(move |cx, body| {
            let head = head.clone();
            done(cx, Ok(StoredResponse { head, body }))
        }),
        Rc::new(move |cx, _| {
            failed(
                cx,
                Err(Error::Type(c"The body of the response broke off".to_owned())),
            )
        }),
    );
}

impl Cache {
    fn new_inherited(storage: &CacheStorage, name: DOMString) -> Cache {
        Cache {
            reflector_: Reflector::new(),
            name: name.traced(),
            storage: Dom::from_ref(storage),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        storage: &CacheStorage,
        name: DOMString,
    ) -> DomRoot<Cache> {
        reflect_dom_object(cx, Box::new(Cache::new_inherited(storage, name)), global)
    }

    fn name(&self) -> CacheName {
        CacheName::Page(self.name.to_string())
    }

    /// The common part of `match()` and `matchAll()`.
    fn find(
        &self,
        cx: &mut JSContext,
        request: Option<RequestOrUSVString>,
        options: &CacheQueryOptions,
        expected: Expected,
    ) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        let only_first = expected == Expected::First;
        let (request, query) = match request
            .map(|request| query_parts(cx, &global, request, options))
            .transpose()
        {
            Ok(None) => (None, CacheQuery::default()),
            Ok(Some(Some((request, query)))) => (Some(request), query),
            Ok(Some(None)) => {
                if only_first {
                    promise.resolve_native(cx, &());
                } else {
                    promise.resolve_native(cx, &Vec::<DomRoot<Response>>::new());
                }
                return promise;
            },
            Err(error) => {
                promise.reject_error(cx, error);
                return promise;
            },
        };
        let operation = CacheOperation::Match {
            cache: Some(self.name()),
            request,
            query,
            only_first,
        };
        self.storage.run(cx, &promise, operation, expected);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn add_all(&self, realm: &mut CurrentRealm, requests: Vec<RequestOrUSVString>) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new_in_realm(realm);

        // Steps 3 and 4: check all requests before the first fetch.
        let mut objects = Vec::with_capacity(requests.len());
        for request in requests {
            let checked = request_object(realm, &global, request).and_then(|request| {
                let stored = request.to_stored(realm);
                check_request(&stored).map(|_| (request, stored))
            });
            match checked {
                Ok(object) => objects.push(object),
                Err(error) => {
                    promise.reject_error(realm, error);
                    return promise;
                },
            }
        }
        if objects.is_empty() {
            promise.resolve_native(realm, &());
            return promise;
        }

        let batch = Rc::new(RefCell::new(Batch {
            entries: vec![None; objects.len()],
            promise: Some(promise.clone()),
            storage: Trusted::new(&*self.storage),
            name: self.name(),
        }));
        for (index, (request, stored)) in objects.into_iter().enumerate() {
            let fetched = Fetch(
                &global,
                RequestOrUSVString::Request(request),
                &RequestInit::empty(),
                realm,
            );
            let succeeded = batch.clone();
            let failed = batch.clone();
            fetched.react(
                realm,
                &global,
                Box::new(move |realm, value| {
                    // Step 5.7: the response must be ok.
                    let response = root_from_handlevalue::<Response>(realm, value)
                        .ok()
                        .filter(|response| response.is_ok());
                    let Some(response) = response else {
                        let error = Error::Type(c"The request failed".to_owned());
                        return succeeded.borrow_mut().fail(realm, error);
                    };
                    let batch = succeeded.clone();
                    let stored = stored.clone();
                    store_response(realm, &response, move |cx, response| match response {
                        Ok(response) => {
                            batch
                                .borrow_mut()
                                .fill(cx, index, (stored.clone(), response));
                        },
                        Err(error) => batch.borrow_mut().fail(cx, error),
                    });
                }),
                Box::new(move |realm, _| {
                    let error = Error::Type(c"The request failed".to_owned());
                    failed.borrow_mut().fail(realm, error);
                }),
            );
        }
        promise
    }
}

impl CacheMethods<crate::DomTypeHolder> for Cache {
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    fn Match(
        &self,
        cx: &mut JSContext,
        request: RequestOrUSVString,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        self.find(cx, Some(request), options, Expected::First)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    fn MatchAll(
        &self,
        cx: &mut JSContext,
        request: Option<RequestOrUSVString>,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        self.find(cx, request, options, Expected::All)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-add>
    fn Add(&self, realm: &mut CurrentRealm, request: RequestOrUSVString) -> RootedPromise {
        self.add_all(realm, vec![request])
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn AddAll(
        &self,
        realm: &mut CurrentRealm,
        requests: Vec<RequestOrUSVString>,
    ) -> RootedPromise {
        self.add_all(realm, requests)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    fn Put(
        &self,
        cx: &mut JSContext,
        request: RequestOrUSVString,
        response: &Response,
    ) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        let request = request_object(cx, &global, request).and_then(|request| {
            let request = request.to_stored(cx);
            check_request(&request).map(|_| request)
        });
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                promise.reject_error(cx, error);
                return promise;
            },
        };
        let storage = Trusted::new(&*self.storage);
        let name = self.name();
        let waiting = promise.clone();
        store_response(cx, response, move |cx, response| match response {
            Ok(response) => {
                let operation =
                    CacheOperation::Put(name.clone(), vec![(request.clone(), response)]);
                storage
                    .root()
                    .run(cx, &waiting, operation, Expected::Nothing);
            },
            Err(error) => waiting.reject_error(cx, error),
        });
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-delete>
    fn Delete(
        &self,
        cx: &mut JSContext,
        request: RequestOrUSVString,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        match query_parts(cx, &global, request, options) {
            Ok(Some((request, query))) => {
                let operation = CacheOperation::Remove {
                    cache: self.name(),
                    request,
                    query,
                };
                self.storage.run(cx, &promise, operation, Expected::Found);
            },
            Ok(None) => promise.resolve_native(cx, &false),
            Err(error) => promise.reject_error(cx, error),
        }
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    fn Keys(
        &self,
        cx: &mut JSContext,
        request: Option<RequestOrUSVString>,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        let (request, query) = match request
            .map(|request| query_parts(cx, &global, request, options))
            .transpose()
        {
            Ok(None) => (None, CacheQuery::default()),
            Ok(Some(Some((request, query)))) => (Some(request), query),
            Ok(Some(None)) => {
                promise.resolve_native(cx, &Vec::<DomRoot<Request>>::new());
                return promise;
            },
            Err(error) => {
                promise.reject_error(cx, error);
                return promise;
            },
        };
        let operation = CacheOperation::Requests {
            cache: self.name(),
            request,
            query,
        };
        self.storage
            .run(cx, &promise, operation, Expected::Requests);
        promise
    }
}

/// The status of a stored response.
pub(crate) fn stored_status(status: u16, message: &[u8]) -> HttpStatus {
    if status == 0 {
        HttpStatus::new_error()
    } else {
        HttpStatus::new_raw(status, message.to_vec())
    }
}
