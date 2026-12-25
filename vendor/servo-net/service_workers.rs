/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The service worker registrations, the pages that they control, and
//! <https://w3c.github.io/ServiceWorker/#handle-fetch> on the side of the network.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use log::{error, warn};
use net_traits::pub_domains::registered_domain_name;
use net_traits::request::{Destination, RedirectMode, Request, RequestMode};
use net_traits::response::{Response, ResponseBody, ResponseType};
use net_traits::service_worker::{
    ServiceWorkerState, WorkerAnswer, WorkerCall, WorkerEntry, WorkerFetch, WorkerRegistration,
    WorkerRegistryMsg, WorkerRequest, WorkerResponse,
};
use net_traits::{NetworkError, ResourceFetchTimingContainer};
use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::GenericCallback;
use servo_base::id::{Index, NamespaceIndex, PipelineId, PipelineNamespaceId};
use servo_url::ServoUrl;
use tokio::sync::mpsc::unbounded_channel;

use crate::async_runtime::spawn_task;
use crate::fetch::methods::{Data, DoneChannel, FetchContext};

const FILE: &str = "service_workers.json";

/// A worker that does not answer for so long is broken: the network answers instead.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    registrations: Vec<WorkerRegistration>,
    /// The scopes of the registrations that control pages.
    controlled: FxHashMap<PipelineId, ServoUrl>,
    connection: Option<GenericCallback<WorkerCall>>,
}

impl State {
    /// Lets the waiting worker of a registration take over if no page uses the old one.
    fn wake_waiting_worker(&self, scope: &ServoUrl) {
        let is_waiting = self
            .registrations
            .iter()
            .any(|registration| registration.scope == *scope && registration.waiting.is_some());
        if is_waiting &&
            !self.controlled.values().any(|other| other == scope) &&
            let Some(connection) = &self.connection
        {
            let _ = connection.send(WorkerCall::Unused(scope.clone()));
        }
    }
}

pub struct ServiceWorkers {
    /// `None` in a private window.
    folder: Option<PathBuf>,
    state: RwLock<State>,
}

/// An installed worker on disk. The ids are only good for one run of the browser.
#[derive(Deserialize, Serialize)]
struct SavedWorker {
    key: String,
    script_url: ServoUrl,
    handles_fetch: bool,
}

#[derive(Deserialize, Serialize)]
struct Saved {
    scope: ServoUrl,
    waiting: Option<SavedWorker>,
    active: Option<SavedWorker>,
}

impl ServiceWorkers {
    pub fn load(folder: Option<PathBuf>) -> ServiceWorkers {
        let saved: Vec<Saved> = folder
            .as_deref()
            .and_then(|folder| servo_base::read_json_from_file(folder, FILE).ok())
            .unwrap_or_default();
        let registrations = saved
            .into_iter()
            .map(|saved| WorkerRegistration {
                id: next_id(),
                scope: saved.scope,
                installing: None,
                waiting: saved
                    .waiting
                    .map(|worker| restore(worker, ServiceWorkerState::Installed)),
                active: saved
                    .active
                    .map(|worker| restore(worker, ServiceWorkerState::Activated)),
            })
            .collect();
        ServiceWorkers {
            folder,
            state: RwLock::new(State {
                registrations,
                ..Default::default()
            }),
        }
    }

    fn save(&self, state: &State) {
        let Some(folder) = &self.folder else {
            return;
        };
        let keep = |worker: &Option<WorkerEntry>| {
            worker.as_ref().map(|worker| SavedWorker {
                key: worker.key.clone(),
                script_url: worker.script_url.clone(),
                handles_fetch: worker.handles_fetch,
            })
        };
        let saved: Vec<_> = state
            .registrations
            .iter()
            .filter(|registration| registration.active.is_some() || registration.waiting.is_some())
            .map(|registration| Saved {
                scope: registration.scope.clone(),
                waiting: keep(&registration.waiting),
                active: keep(&registration.active),
            })
            .collect();
        servo_base::write_json_to_file(&saved, folder, FILE);
    }

    pub(crate) fn handle(&self, message: WorkerRegistryMsg) {
        match message {
            WorkerRegistryMsg::Connect(connection) => {
                self.state.write().connection = Some(connection);
            },
            WorkerRegistryMsg::Set(registration) => {
                let mut state = self.state.write();
                match state
                    .registrations
                    .iter_mut()
                    .find(|other| other.scope == registration.scope)
                {
                    Some(other) => *other = *registration,
                    None => state.registrations.push(*registration),
                }
                self.save(&state);
            },
            WorkerRegistryMsg::Remove(scope) => {
                let mut state = self.state.write();
                state
                    .registrations
                    .retain(|registration| registration.scope != scope);
                state.controlled.retain(|_, controller| *controller != scope);
                self.save(&state);
            },
            WorkerRegistryMsg::Of(origin, callback) => {
                let found = self
                    .state
                    .read()
                    .registrations
                    .iter()
                    .filter(|registration| registration.scope.origin() == origin)
                    .cloned()
                    .collect();
                let _ = callback.send(found);
            },
            WorkerRegistryMsg::ControllerOf(page, sender) => {
                let state = self.state.read();
                let found = state.controlled.get(&page).and_then(|scope| {
                    state
                        .registrations
                        .iter()
                        .find(|registration| registration.scope == *scope)
                });
                let _ = sender.send(found.cloned().map(Box::new));
            },
            WorkerRegistryMsg::ClientsOf(scope, sender) => {
                let state = self.state.read();
                let pages = state
                    .controlled
                    .iter()
                    .filter(|(_, other)| **other == scope)
                    .map(|(page, _)| *page)
                    .collect();
                let _ = sender.send(pages);
            },
            WorkerRegistryMsg::Control(scope, pages) => {
                let mut state = self.state.write();
                for page in pages {
                    state.controlled.insert(page, scope.clone());
                }
            },
            WorkerRegistryMsg::ClientGone(page) => {
                if self.state.read().controlled.is_empty() {
                    return;
                }
                let mut state = self.state.write();
                if let Some(scope) = state.controlled.remove(&page) {
                    state.wake_waiting_worker(&scope);
                }
            },
        }
    }

    /// The user deletes the data of some sites, or with `None` of all.
    pub(crate) fn clear_sites(&self, sites: Option<&[String]>) {
        let mut state = self.state.write();
        if state.registrations.is_empty() {
            return;
        }
        state.registrations.retain(|registration| {
            sites.is_some_and(|sites| {
                registered_domain_name(&registration.scope)
                    .is_none_or(|domain| !sites.contains(&domain.to_string()))
            })
        });
        self.save(&state);
    }

    /// The registration whose worker answers a request, and where to ask it.
    fn find(&self, request: &Request) -> Option<(ServoUrl, GenericCallback<WorkerCall>)> {
        if self.state.read().registrations.is_empty() {
            return None;
        }
        let page = request.pipeline_id?;
        let is_navigation = request.mode == RequestMode::Navigate;
        let url = request.current_url();
        let found = {
            let state = self.state.read();
            let registration = if is_navigation {
                WorkerRegistration::matching(&state.registrations, &url)
            } else {
                let scope = state.controlled.get(&page)?;
                state
                    .registrations
                    .iter()
                    .find(|registration| registration.scope == *scope)
            };
            registration
                .and_then(|registration| {
                    let worker = registration.active.as_ref()?;
                    Some((registration.scope.clone(), worker.handles_fetch))
                })
                .zip(state.connection.clone())
        };
        if is_navigation {
            // The new page belongs to the worker, also if that has nothing to say about requests.
            let mut state = self.state.write();
            match &found {
                Some(((scope, _), _)) => {
                    state.wake_waiting_worker(scope);
                    state.controlled.insert(page, scope.clone());
                },
                None => {
                    state.controlled.remove(&page);
                },
            }
        }
        let ((scope, handles_fetch), connection) = found?;
        let is_possible = handles_fetch &&
            request.body.is_none() &&
            request.destination != Destination::ServiceWorker &&
            matches!(url.scheme(), "http" | "https");
        is_possible.then_some((scope, connection))
    }

    /// Lets a service worker answer. `None` if the network has to.
    pub(crate) async fn fetch(
        &self,
        request: &Request,
        timing: &ResourceFetchTimingContainer,
        done_chan: &mut DoneChannel,
        context: &FetchContext,
    ) -> Option<Response> {
        let (scope, connection) = self.find(request)?;
        let (sender, mut receiver) = unbounded_channel();
        let answer = GenericCallback::new(move |answer| {
            if let Ok(answer) = answer {
                let _ = sender.send(answer);
            }
        })
        .ok()?;
        let question = Box::new(WorkerFetch {
            scope,
            request: WorkerRequest {
                url: request.current_url(),
                method: request.method.clone(),
                headers: request.headers.clone(),
                mode: request.mode.clone(),
                credentials_mode: request.credentials_mode,
                cache_mode: request.cache_mode,
                redirect_mode: request.redirect_mode,
                destination: request.destination,
                referrer: request.referrer.clone(),
                referrer_policy: request.referrer_policy,
                integrity: request.integrity_metadata.clone(),
                reload_navigation: request.reload_navigation,
                history_navigation: request.history_navigation,
            },
            client: request.pipeline_id,
            answer,
        });
        if connection.send(WorkerCall::Fetch(question)).is_err() {
            return None;
        }
        let head = match tokio::time::timeout(PATIENCE, receiver.recv()).await {
            Ok(Some(WorkerAnswer::Head(head))) => *head,
            Ok(Some(WorkerAnswer::NotHandled) | None) => return None,
            Ok(Some(_)) => {
                return Some(Response::network_error(NetworkError::ResourceLoadError(
                    "The service worker failed".into(),
                )));
            },
            Err(_) => {
                warn!("A service worker does not answer for {}", request.current_url());
                return None;
            },
        };
        if is_forbidden(request, &head) {
            error!("A service worker answered in a way that the request does not allow");
            return Some(Response::network_error(NetworkError::ResourceLoadError(
                "The response of the service worker is not allowed for this request".into(),
            )));
        }

        let url = head.url.unwrap_or_else(|| request.current_url());
        let mut response = Response::new(url.clone(), timing.inner().clone());
        response.resource_timing = timing.clone();
        response.url_list = if head.redirected {
            vec![request.current_url(), url]
        } else {
            vec![url]
        };
        response.status = head.status;
        response.headers = head.headers;
        response.referrer = request.referrer.to_url().cloned();
        response.referrer_policy = request.referrer_policy;
        response.return_internal = false;
        *response.body.lock() = ResponseBody::Receiving(vec![]);
        let body = response.body.clone();
        let aborted = response.aborted.clone();

        let (done_sender, done_receiver) = unbounded_channel();
        *done_chan = Some((done_sender.clone(), done_receiver));
        let cancellation = context.cancellation_listener.clone();
        spawn_task(async move {
            loop {
                let answer = tokio::select! {
                    answer = receiver.recv() => answer,
                    _ = cancellation.clone().cancellation_notified() => {
                        *body.lock() = ResponseBody::Done(vec![]);
                        let _ = done_sender.send(Data::Cancelled);
                        return;
                    },
                };
                match answer {
                    Some(WorkerAnswer::Chunk(chunk)) => {
                        if let ResponseBody::Receiving(body) = &mut *body.lock() {
                            body.extend_from_slice(&chunk);
                        }
                        let _ = done_sender.send(Data::Payload(chunk.into(), None));
                    },
                    Some(WorkerAnswer::End) => {
                        let mut body = body.lock();
                        if let ResponseBody::Receiving(received) = &mut *body {
                            *body = ResponseBody::Done(std::mem::take(received));
                        }
                        let _ = done_sender.send(Data::Done);
                        return;
                    },
                    _ => {
                        aborted.store(true, Ordering::Release);
                        *body.lock() = ResponseBody::Done(vec![]);
                        let _ = done_sender.send(Data::Error(NetworkError::ResourceLoadError(
                            "The answer of the service worker broke off".into(),
                        )));
                        return;
                    },
                }
            }
        });
        Some(match head.kind {
            // A response that the worker made itself hides nothing.
            ResponseType::Default => response.to_filtered(ResponseType::Basic),
            kind => response.to_filtered(kind),
        })
    }
}

/// Step 3.5.7 of <https://fetch.spec.whatwg.org/#concept-http-fetch>
fn is_forbidden(request: &Request, response: &WorkerResponse) -> bool {
    let is_wrong_kind = match response.kind {
        ResponseType::Error(_) => true,
        ResponseType::Cors => request.mode == RequestMode::SameOrigin,
        ResponseType::Opaque => request.mode != RequestMode::NoCors,
        ResponseType::OpaqueRedirect => request.redirect_mode != RedirectMode::Manual,
        _ => false,
    };
    is_wrong_kind || (response.redirected && request.redirect_mode != RedirectMode::Follow)
}

fn restore(worker: SavedWorker, state: ServiceWorkerState) -> WorkerEntry {
    WorkerEntry {
        id: next_id(),
        key: worker.key,
        script_url: worker.script_url,
        state,
        handles_fetch: worker.handles_fetch,
    }
}

/// An id for something from disk. The namespace is one that the constellation never gives away.
fn next_id<Kind>() -> NamespaceIndex<Kind> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NamespaceIndex {
        namespace_id: PipelineNamespaceId(u32::MAX),
        index: Index::new(NEXT.fetch_add(1, Ordering::Relaxed)).expect("ids start with one"),
    }
}
