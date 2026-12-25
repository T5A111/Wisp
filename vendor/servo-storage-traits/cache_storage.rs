/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{GenericCallback, GenericSender};
use servo_url::ImmutableOrigin;

pub type StoredHeaders = Vec<(String, Vec<u8>)>;

/// The request of a cache entry, or the one to look for.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StoredRequest {
    pub method: String,
    pub url: String,
    pub headers: StoredHeaders,
}

/// <https://fetch.spec.whatwg.org/#concept-response-type>
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub enum StoredKind {
    #[default]
    Default,
    Basic,
    Cors,
    Opaque,
}

/// The response of a cache entry without its body.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StoredHead {
    pub kind: StoredKind,
    pub url: Option<String>,
    pub redirected: bool,
    pub status: u16,
    pub status_text: Vec<u8>,
    pub headers: StoredHeaders,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StoredResponse {
    pub head: StoredHead,
    pub body: Vec<u8>,
}

/// <https://w3c.github.io/ServiceWorker/#dictdef-cachequeryoptions>
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct CacheQuery {
    pub ignore_search: bool,
    pub ignore_method: bool,
    pub ignore_vary: bool,
}

/// A cache of an origin.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum CacheName {
    /// A cache that the page made and named.
    Page(String),
    /// The scripts of a service worker, which pages cannot see.
    Scripts(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheOperation {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    Has(CacheName),
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    Open(CacheName),
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-delete>
    Delete(CacheName),
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    Names,
    /// The responses for a request, or all. Without a cache, all caches of the page in the order
    /// of their creation.
    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    Match {
        cache: Option<CacheName>,
        request: Option<StoredRequest>,
        query: CacheQuery,
        only_first: bool,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    Requests {
        cache: CacheName,
        request: Option<StoredRequest>,
        query: CacheQuery,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    Put(CacheName, Vec<(StoredRequest, StoredResponse)>),
    /// <https://w3c.github.io/ServiceWorker/#cache-delete>
    Remove {
        cache: CacheName,
        request: StoredRequest,
        query: CacheQuery,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheAnswer {
    Done,
    Found(bool),
    Names(Vec<String>),
    Responses(Vec<StoredResponse>),
    Requests(Vec<StoredRequest>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheStorageThreadMessage {
    Run {
        origin: ImmutableOrigin,
        operation: CacheOperation,
        /// Gets one answer for each operation, in their order.
        callback: GenericCallback<Result<CacheAnswer, String>>,
    },
    /// The origins with caches.
    ListOrigins(GenericSender<Vec<String>>),
    /// The user deletes the data of some sites.
    ClearSites(GenericSender<()>, Vec<String>),
    Exit(GenericSender<()>),
}
