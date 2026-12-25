/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! What the network, the pages and the service workers tell each other.
//!
//! The network keeps the registrations, because it must know for each request whether a service
//! worker answers it, and keeps them on disk. The manager of an origin runs the workers.

use http::{HeaderMap, Method};
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{GenericCallback, GenericSender};
use servo_base::id::{PipelineId, ServiceWorkerId, ServiceWorkerRegistrationId};
use servo_url::{ImmutableOrigin, ServoUrl};

use crate::ReferrerPolicy;
use crate::http_status::HttpStatus;
use crate::request::{
    CacheMode, CredentialsMode, Destination, RedirectMode, Referrer, RequestMode,
};
use crate::response::ResponseType;

/// <https://w3c.github.io/ServiceWorker/#dfn-state>
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ServiceWorkerState {
    Parsed,
    Installing,
    Installed,
    Activating,
    Activated,
    Redundant,
}

/// A service worker of a registration.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WorkerEntry {
    pub id: ServiceWorkerId,
    /// The name of its stored scripts.
    pub key: String,
    pub script_url: ServoUrl,
    pub state: ServiceWorkerState,
    /// Whether it listens for `fetch`: without that, requests need not start it.
    pub handles_fetch: bool,
}

/// <https://w3c.github.io/ServiceWorker/#dfn-service-worker-registration>
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WorkerRegistration {
    pub id: ServiceWorkerRegistrationId,
    pub scope: ServoUrl,
    pub installing: Option<WorkerEntry>,
    pub waiting: Option<WorkerEntry>,
    pub active: Option<WorkerEntry>,
}

impl WorkerRegistration {
    /// <https://w3c.github.io/ServiceWorker/#get-newest-worker>
    pub fn newest(&self) -> Option<&WorkerEntry> {
        self.installing
            .as_ref()
            .or(self.waiting.as_ref())
            .or(self.active.as_ref())
    }

    /// <https://w3c.github.io/ServiceWorker/#scope-match-algorithm>
    pub fn matching<'a>(all: &'a [WorkerRegistration], url: &ServoUrl) -> Option<&'a Self> {
        all.iter()
            .filter(|registration| {
                registration.scope.origin() == url.origin() &&
                    url.as_str().starts_with(registration.scope.as_str())
            })
            .max_by_key(|registration| registration.scope.as_str().len())
    }
}

/// The parts of a request that a service worker sees. Requests with a body never come here.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkerRequest {
    pub url: ServoUrl,
    #[serde(
        deserialize_with = "::hyper_serde::deserialize",
        serialize_with = "::hyper_serde::serialize"
    )]
    pub method: Method,
    #[serde(
        deserialize_with = "::hyper_serde::deserialize",
        serialize_with = "::hyper_serde::serialize"
    )]
    pub headers: HeaderMap,
    pub mode: RequestMode,
    pub credentials_mode: CredentialsMode,
    pub cache_mode: CacheMode,
    pub redirect_mode: RedirectMode,
    pub destination: Destination,
    pub referrer: Referrer,
    pub referrer_policy: ReferrerPolicy,
    pub integrity: String,
    pub reload_navigation: bool,
    pub history_navigation: bool,
}

/// <https://w3c.github.io/ServiceWorker/#handle-fetch>
#[derive(Debug, Deserialize, Serialize)]
pub struct WorkerFetch {
    pub scope: ServoUrl,
    pub request: WorkerRequest,
    /// The page that asks; for a navigation, the page that comes.
    pub client: Option<PipelineId>,
    pub answer: GenericCallback<WorkerAnswer>,
}

impl WorkerFetch {
    pub fn is_navigation(&self) -> bool {
        self.request.mode == RequestMode::Navigate
    }
}

/// The parts of a response before its body.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkerResponse {
    pub kind: ResponseType,
    pub url: Option<ServoUrl>,
    pub redirected: bool,
    pub status: HttpStatus,
    #[serde(
        deserialize_with = "::hyper_serde::deserialize",
        serialize_with = "::hyper_serde::serialize"
    )]
    pub headers: HeaderMap,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum WorkerAnswer {
    /// The network has to answer.
    NotHandled,
    Head(Box<WorkerResponse>),
    Chunk(#[serde(with = "serde_bytes")] Vec<u8>),
    End,
    /// The worker answered with an error, or its body broke off.
    Error,
}

/// What the network has to tell the managers of service workers.
#[derive(Debug, Deserialize, Serialize)]
pub enum WorkerCall {
    Fetch(Box<WorkerFetch>),
    /// No page uses the registration any more, so that its waiting worker can take over.
    Unused(ServoUrl),
}

/// Messages about registrations to the network.
#[derive(Debug, Deserialize, Serialize)]
pub enum WorkerRegistryMsg {
    /// Where calls for service workers go to.
    Connect(GenericCallback<WorkerCall>),
    /// Adds or replaces a registration.
    Set(Box<WorkerRegistration>),
    Remove(ServoUrl),
    Of(ImmutableOrigin, GenericCallback<Vec<WorkerRegistration>>),
    /// The registration that controls a page.
    ControllerOf(PipelineId, GenericSender<Option<Box<WorkerRegistration>>>),
    /// The pages that the registration controls.
    ClientsOf(ServoUrl, GenericSender<Vec<PipelineId>>),
    /// Puts pages under the control of a registration.
    Control(ServoUrl, Vec<PipelineId>),
    ClientGone(PipelineId),
}
