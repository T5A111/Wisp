/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object;
use servo_base::id::ServiceWorkerRegistrationId;
use servo_constellation_traits::JobType;
use servo_url::ServoUrl;

use crate::dom::RootedPromise;
use crate::dom::bindings::codegen::Bindings::ServiceWorkerRegistrationBinding::{
    ServiceWorkerRegistrationMethods, ServiceWorkerUpdateViaCache,
};
use crate::dom::bindings::error::Error;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::{ByteString, USVString};
use crate::dom::cookiestoremanager::CookieStoreManager;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::navigationpreloadmanager::NavigationPreloadManager;
use crate::dom::promise::Promise;
use crate::dom::serviceworker::ServiceWorker;
use crate::dom::serviceworkercontainer::ServiceWorkerContainer;

#[dom_struct]
pub(crate) struct ServiceWorkerRegistration {
    eventtarget: EventTarget,
    active: MutNullableDom<ServiceWorker>,
    installing: MutNullableDom<ServiceWorker>,
    waiting: MutNullableDom<ServiceWorker>,
    navigation_preload: MutNullableDom<NavigationPreloadManager>,
    // Each ServiceWorkerRegistration has an associated CookieStoreManager object.
    // https://cookiestore.spec.whatwg.org/#dom-serviceworkerregistration-cookies
    cookie_manager: MutNullableDom<CookieStoreManager>,
    #[no_trace]
    scope: ServoUrl,
    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-navigation-preload-enabled>
    navigation_preload_enabled: Cell<bool>,
    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-navigation-preload-header-value>
    navigation_preload_header_value: DomRefCell<ByteString>,
    update_via_cache: ServiceWorkerUpdateViaCache,
    uninstalling: Cell<bool>,
    #[no_trace]
    registration_id: ServiceWorkerRegistrationId,
}

impl ServiceWorkerRegistration {
    fn new_inherited(
        scope: ServoUrl,
        registration_id: ServiceWorkerRegistrationId,
    ) -> ServiceWorkerRegistration {
        ServiceWorkerRegistration {
            eventtarget: EventTarget::new_inherited(),
            active: MutNullableDom::new(None),
            installing: MutNullableDom::new(None),
            waiting: MutNullableDom::new(None),
            navigation_preload: MutNullableDom::new(None),
            cookie_manager: MutNullableDom::new(None),
            scope,
            // https://w3c.github.io/ServiceWorker/#service-worker-registration-navigation-preload-enabled
            // A service worker registration has an associated navigation preload enabled,
            // which is a boolean. It is initially set to false.
            navigation_preload_enabled: Cell::new(false),
            // https://w3c.github.io/ServiceWorker/#service-worker-registration-navigation-preload-header-value
            // A service worker registration has an associated navigation preload header value,
            // which is a byte sequence. It is initially set to `true`.
            navigation_preload_header_value: DomRefCell::new(ByteString::new(b"true".to_vec())),
            update_via_cache: ServiceWorkerUpdateViaCache::Imports,
            uninstalling: Cell::new(false),
            registration_id,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        scope: ServoUrl,
        registration_id: ServiceWorkerRegistrationId,
    ) -> DomRoot<ServiceWorkerRegistration> {
        reflect_dom_object(
            cx,
            Box::new(ServiceWorkerRegistration::new_inherited(
                scope,
                registration_id,
            )),
            global,
        )
    }

    /// <https://cookiestore.spec.whatwg.org/#subscribe>
    pub(crate) fn scope_url(&self) -> &ServoUrl {
        // Let url be registration's scope URL.
        &self.scope
    }

    /// Does this registration have an active worker?
    pub(crate) fn is_active(&self) -> bool {
        self.active.get().is_some()
    }

    pub(crate) fn set_workers(
        &self,
        installing: Option<&ServiceWorker>,
        waiting: Option<&ServiceWorker>,
        active: Option<&ServiceWorker>,
    ) {
        self.installing.set(installing);
        self.waiting.set(waiting);
        self.active.set(active);
    }

    pub(crate) fn get_navigation_preload_header_value(&self) -> ByteString {
        self.navigation_preload_header_value.borrow().clone()
    }

    pub(crate) fn set_navigation_preload_header_value(&self, value: ByteString) {
        let mut header_value = self.navigation_preload_header_value.borrow_mut();
        *header_value = value;
    }

    pub(crate) fn get_navigation_preload_enabled(&self) -> bool {
        self.navigation_preload_enabled.get()
    }

    pub(crate) fn set_navigation_preload_enabled(&self, flag: bool) {
        self.navigation_preload_enabled.set(flag)
    }

    /// Schedules a job for this registration.
    fn schedule(&self, cx: &mut JSContext, job_type: JobType, promise: &RootedPromise) {
        let global = self.global();
        let script_url = self
            .get_newest_worker()
            .map(|worker| worker.get_script_url())
            .unwrap_or_else(|| self.scope.clone());
        match ServiceWorkerContainer::of_global(cx, &global) {
            Some(container) => {
                container.schedule(cx, job_type, self.scope.clone(), script_url, promise)
            },
            None => promise.reject_error(cx, Error::InvalidState(None)),
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#get-newest-worker-algorithm>
    pub(crate) fn get_newest_worker(&self) -> Option<DomRoot<ServiceWorker>> {
        self.installing
            .get()
            .or_else(|| self.waiting.get())
            .or_else(|| self.active.get())
    }
}

pub(crate) fn longest_prefix_match(stored_scope: &ServoUrl, potential_match: &ServoUrl) -> bool {
    if stored_scope.origin() != potential_match.origin() {
        return false;
    }
    let scope_chars = stored_scope.path().chars();
    let matching_chars = potential_match.path().chars();
    if scope_chars.count() > matching_chars.count() {
        return false;
    }

    stored_scope
        .path()
        .chars()
        .zip(potential_match.path().chars())
        .all(|(scope, matched)| scope == matched)
}

impl ServiceWorkerRegistrationMethods<crate::DomTypeHolder> for ServiceWorkerRegistration {
    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-installing-attribute>
    fn GetInstalling(&self) -> Option<DomRoot<ServiceWorker>> {
        self.installing.get()
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerregistration-unregister>
    fn Unregister(&self, cx: &mut JSContext) -> RootedPromise {
        let promise = Promise::new(cx, &self.global());
        self.schedule(cx, JobType::Unregister, &promise);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerregistration-update>
    fn Update(&self, cx: &mut JSContext) -> RootedPromise {
        let promise = Promise::new(cx, &self.global());
        if self.get_newest_worker().is_none() {
            promise.reject_error(cx, Error::InvalidState(None));
            return promise;
        }
        self.schedule(cx, JobType::Update, &promise);
        promise
    }

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkerregistration-onupdatefound>
    event_handler!(updatefound, GetOnupdatefound, SetOnupdatefound);

    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-active-attribute>
    fn GetActive(&self) -> Option<DomRoot<ServiceWorker>> {
        self.active.get()
    }

    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-waiting-attribute>
    fn GetWaiting(&self) -> Option<DomRoot<ServiceWorker>> {
        self.waiting.get()
    }

    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-scope-attribute>
    fn Scope(&self) -> USVString {
        USVString(self.scope.as_str().to_owned())
    }

    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-updateviacache>
    fn UpdateViaCache(&self) -> ServiceWorkerUpdateViaCache {
        self.update_via_cache
    }

    /// <https://w3c.github.io/ServiceWorker/#service-worker-registration-navigationpreload>
    fn NavigationPreload(&self, cx: &mut JSContext) -> DomRoot<NavigationPreloadManager> {
        self.navigation_preload
            .or_init(|| NavigationPreloadManager::new(cx, &self.global(), self))
    }

    /// <https://cookiestore.spec.whatwg.org/#dom-serviceworkerregistration-cookies>
    fn Cookies(&self, cx: &mut JSContext) -> DomRoot<CookieStoreManager> {
        // The cookies getter steps are to return this's associated
        // CookieStoreManager object.
        self.cookie_manager
            .or_init(|| CookieStoreManager::new(cx, &self.global(), self))
    }
}
