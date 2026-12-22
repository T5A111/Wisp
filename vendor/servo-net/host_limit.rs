/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! At most six requests at a time for a host without HTTP/2, as in other browsers.
//! Firewalls take a connection for every picture of a page for an attack.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};

use hyper::body::{Body, Bytes, Frame, SizeHint};
use parking_lot::Mutex;
use servo_url::ServoUrl;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const REQUESTS: usize = 6;
/// Pictures leave room for scripts and styles that are found after them.
const PICTURES: usize = 5;
/// Beyond this many hosts, those without a request are forgotten.
const HOSTS: usize = 256;

struct Host {
    /// Closed as soon as the host turns out to use HTTP/2, which needs no limit.
    requests: Arc<Semaphore>,
    pictures: Arc<Semaphore>,
}

static LIMITS: LazyLock<Mutex<HashMap<String, Arc<Host>>>> = LazyLock::new(Default::default);

fn host_for(url: &ServoUrl) -> Arc<Host> {
    let mut limits = LIMITS.lock();
    if limits.len() >= HOSTS {
        limits.retain(|_, host| {
            host.requests.is_closed() || host.requests.available_permits() < REQUESTS
        });
    }
    if limits.len() >= HOSTS * 4 {
        limits.clear();
    }
    limits
        .entry(url.origin().ascii_serialization().into_owned())
        .or_insert_with(|| {
            Arc::new(Host {
                requests: Arc::new(Semaphore::new(REQUESTS)),
                pictures: Arc::new(Semaphore::new(PICTURES)),
            })
        })
        .clone()
}

/// The right to send a request. It ends with the response.
pub(crate) struct Turn {
    host: Arc<Host>,
    _permits: [Option<OwnedSemaphorePermit>; 2],
}

/// Wait until a request may be sent.
pub(crate) async fn turn(url: &ServoUrl, is_picture: bool) -> Turn {
    let host = host_for(url);
    let picture = match is_picture {
        true => host.pictures.clone().acquire_owned().await.ok(),
        false => None,
    };
    let request = host.requests.clone().acquire_owned().await.ok();
    Turn {
        host,
        _permits: [request, picture],
    }
}

/// A request that is sent at once.
pub(crate) fn no_wait(url: &ServoUrl) -> Turn {
    Turn {
        host: host_for(url),
        _permits: [None, None],
    }
}

impl Turn {
    pub(crate) fn uses_http2(&self) {
        self.host.pictures.close();
        self.host.requests.close();
    }

    pub(crate) fn hold<B>(self, body: B) -> HeldBody<B> {
        HeldBody {
            body,
            turn: Some(self),
        }
    }
}

/// A response body that keeps the turn until its end.
pub(crate) struct HeldBody<B> {
    body: B,
    turn: Option<Turn>,
}

impl<B: Body<Data = Bytes> + Unpin> Body for HeldBody<B> {
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, B::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(context);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) {
            self.turn = None;
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn six_at_a_time() {
        let url = ServoUrl::parse("https://limit.test/a").unwrap();
        let mut turns = Vec::new();
        for _ in 0..PICTURES {
            turns.push(turn(&url, true).await);
        }
        let short = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(short, turn(&url, true)).await.is_err());
        turns.push(turn(&url, false).await);
        assert!(tokio::time::timeout(short, turn(&url, false)).await.is_err());
        turns.pop();
        let last = tokio::time::timeout(short, turn(&url, false)).await.unwrap();
        last.uses_http2();
        assert!(tokio::time::timeout(short, turn(&url, true)).await.is_ok());
    }
}
