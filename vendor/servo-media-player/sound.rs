/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: Which pages make sound, and silencing a whole page. The page itself cannot
//! see that it is silenced, and its own `muted` attribute stays in effect.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use servo_base::id::WebViewId;

type Silence = Arc<dyn Fn(bool) + Send + Sync>;
type Sink = Box<dyn Fn(WebViewId, bool) + Send + Sync>;

struct Entry {
    view: WebViewId,
    /// The page muted this source itself.
    muted: bool,
    playing: bool,
    silence: Silence,
}

#[derive(Default)]
struct State {
    next: u64,
    entries: HashMap<u64, Entry>,
    silenced: HashSet<WebViewId>,
}

impl State {
    fn audible(&self, view: WebViewId) -> bool {
        self.entries
            .values()
            .any(|e| e.view == view && e.playing && !e.muted)
    }
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
/// The desktop tests make no sound, but report it as usual.
static QUIET: LazyLock<bool> = LazyLock::new(|| std::env::var_os("WISP_TEST_QUIET").is_some());
static SINK: OnceLock<Sink> = OnceLock::new();

/// Reports when a page begins or ends to play sound, silenced or not.
pub fn set_sink(sink: Sink) -> bool {
    SINK.set(sink).is_ok()
}

/// Change something and report the page if that made a difference.
fn change<T>(view: WebViewId, edit: impl FnOnce(&mut State) -> T) -> T {
    let (result, before, after) = {
        let mut state = STATE.lock().unwrap();
        let before = state.audible(view);
        let result = edit(&mut state);
        (result, before, state.audible(view))
    };
    if before != after &&
        let Some(sink) = SINK.get()
    {
        sink(view, after);
    }
    result
}

/// Something in a page that can make sound. Dropping it ends that.
pub struct Source {
    id: u64,
    view: WebViewId,
}

impl Source {
    /// `silence` is never called while the state is locked.
    pub fn new(view: WebViewId, muted: bool, silence: Silence) -> Self {
        let (id, quiet) = {
            let mut state = STATE.lock().unwrap();
            state.next += 1;
            let id = state.next;
            let entry = Entry {
                view,
                muted,
                playing: false,
                silence: silence.clone(),
            };
            state.entries.insert(id, entry);
            (id, muted || state.silenced.contains(&view))
        };
        silence(quiet || *QUIET);
        Self { id, view }
    }
    pub fn set_muted(&self, muted: bool) {
        change(self.view, |state| {
            if let Some(entry) = state.entries.get_mut(&self.id) {
                entry.muted = muted;
            }
        });
        apply(self.id);
    }
    pub fn set_playing(&self, playing: bool) {
        change(self.view, |state| {
            if let Some(entry) = state.entries.get_mut(&self.id) {
                entry.playing = playing;
            }
        });
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        change(self.view, |state| state.entries.remove(&self.id));
    }
}

fn apply(id: u64) {
    let found = {
        let state = STATE.lock().unwrap();
        state.entries.get(&id).map(|e| {
            (
                e.silence.clone(),
                e.muted || state.silenced.contains(&e.view),
            )
        })
    };
    if let Some((silence, quiet)) = found {
        silence(quiet || *QUIET);
    }
}

/// Silence everything in a page, now and later, or stop doing so.
pub fn silence(view: WebViewId, on: bool) {
    let ids: Vec<u64> = {
        let mut state = STATE.lock().unwrap();
        if on {
            state.silenced.insert(view);
        } else {
            state.silenced.remove(&view);
        }
        let of_view = state.entries.iter().filter(|(_, e)| e.view == view);
        of_view.map(|(id, _)| *id).collect()
    };
    if ids.is_empty() {
        return;
    }
    // A player may be busy, and the caller draws the window.
    let _ = std::thread::Builder::new()
        .name("Silence".into())
        .spawn(move || ids.into_iter().for_each(apply));
}
