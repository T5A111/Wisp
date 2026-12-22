use super::{media_policy, storage::Storage};
use crate::engine::delegate::Event;
use libservo::{JSValue, LoadStatus, WebView, WebViewId};
use std::time::Duration;
use url::Url;
use winit::event_loop::EventLoopProxy;

pub const SPACES: [&str; 3] = ["個人", "工作", "娛樂"];
enum TabEngineBackend {
    Servo(WebView),
    NativeDrm(WebView), // hidden Servo return context, never the native controller
    DormantDrm,
    Hibernated,
}
pub struct Tab {
    pub space: usize,
    pub id: u64,
    pub title: String,
    pub pinned: bool,
    pub folder: String,
    pub home: bool,
    pub icon: Option<crate::ui::favicon::Favicon>,
    pub url: Url,
    backend: TabEngineBackend,
    timer: Option<tokio::task::JoinHandle<()>>,
    generation: u64,
    pending_url: Option<Url>,
    restore: Option<[f64; 2]>,
}
impl Tab {
    pub fn live(&self) -> Option<&WebView> {
        match &self.backend {
            TabEngineBackend::Servo(v) | TabEngineBackend::NativeDrm(v) => Some(v),
            TabEngineBackend::Hibernated | TabEngineBackend::DormantDrm => None,
        }
    }
    pub fn native(&self) -> bool {
        matches!(
            self.backend,
            TabEngineBackend::NativeDrm(_) | TabEngineBackend::DormantDrm
        )
    }
    pub fn enter_native(&mut self, url: Url) {
        debug_assert!(crate::engine::router::eligible(&url));
        if !self.native() {
            let Some(view) = self.live().cloned() else {
                return;
            };
            self.cancel();
            view.set_focused(false);
            view.hide();
            media_policy::background(&view);
            self.backend = TabEngineBackend::NativeDrm(view);
            self.pending_url = None;
            self.restore = None;
            self.home = false;
            self.icon = None;
        }
        self.title = url.host_str().unwrap_or_default().into();
        self.url = url;
    }
    fn cancel(&mut self) {
        self.generation += 1;
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
    fn refresh(&mut self) -> bool {
        let Some(view) = self.live() else {
            return false;
        };
        let Some(url) = view.url() else { return false };
        let title = view
            .page_title()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| match url.scheme() {
                "about" => "新增分頁".into(),
                "data" => "本機頁面".into(),
                _ => url.host_str().unwrap_or(url.as_str()).into(),
            });
        if url.origin() != self.url.origin() {
            self.icon = None;
        }
        if url.as_str() != "about:blank" {
            self.home = false;
        }
        let changed = url != self.url;
        if changed {
            self.restore = None;
        }
        self.url = url;
        self.title = title;
        changed
    }
}
#[derive(Clone)]
pub struct Closed {
    pub space: usize,
    pub url: Url,
    pub home: bool,
    pub pinned: bool,
    pub folder: String,
    pub index: usize,
}
pub struct Tabs {
    pub downloads: super::downloads::Downloads,
    pub drm: std::rc::Rc<std::cell::Cell<bool>>,
    pub filter: std::rc::Rc<crate::engine::net_interceptor::Filter>,
    pub space: usize,
    pub last: [u64; 3],
    pub collapsed: [std::collections::HashSet<String>; SPACES.len()],
    pub closed: Vec<Closed>,
    pub items: Vec<Tab>,
    pub active: u64,
    next: u64,
    pub db: Storage,
    pub delay: Duration,
    runtime: tokio::runtime::Runtime,
    proxy: EventLoopProxy<Event>,
}
impl Tabs {
    pub fn new(proxy: EventLoopProxy<Event>) -> Result<Self, Box<dyn std::error::Error>> {
        let db = Storage::open()?;
        let seconds = std::env::var("WISP_SLEEP_SECONDS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| db.option("delay"))
            .unwrap_or(300)
            .clamp(1, 86400);
        Ok(Self {
            downloads: Default::default(),
            drm: std::rc::Rc::new(std::cell::Cell::new(db.option("drm").unwrap_or(1) != 0)),
            filter: std::rc::Rc::new(crate::engine::net_interceptor::Filter::load(
                db.option("block").unwrap_or(1) != 0,
            )),
            items: vec![],
            space: 0,
            last: [0; 3],
            closed: vec![],
            collapsed: Default::default(),
            active: 0,
            next: 1,
            db,
            delay: Duration::from_secs(seconds),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_time()
                .enable_io()
                .build()?,
            proxy,
        })
    }
    pub fn download(&mut self, url: Url) {
        self.downloads.start(&self.runtime, url);
    }
    pub fn index(&self, id: u64) -> usize {
        self.items
            .iter()
            .position(|t| t.id == id)
            .expect("registered tab")
    }
    pub fn find(&self, id: WebViewId) -> Option<usize> {
        self.items
            .iter()
            .position(|t| t.live().is_some_and(|v| v.id() == id))
    }
    pub fn insert(&mut self, v: WebView, url: Url) -> u64 {
        let id = self.next;
        self.next += 1;
        self.items.push(Tab {
            space: self.space,
            id,
            title: "新增分頁".into(),
            url,
            pinned: false,
            folder: String::new(),
            home: false,
            icon: None,
            backend: TabEngineBackend::Servo(v),
            timer: None,
            generation: 0,
            pending_url: None,
            restore: None,
        });
        id
    }
    pub fn pin(&mut self, id: u64) {
        let i = self.index(id);
        self.items[i].pinned ^= true;
        self.items[i].folder.clear();
        self.items.sort_by_key(|t| !t.pinned);
    }
    pub fn organize(&mut self, id: u64, folder: String, rename: bool) {
        let i = self.index(id);
        let old = self.items[i].folder.clone();
        self.collapsed[self.space].remove(&folder);
        if rename && !old.is_empty() {
            for t in &mut self.items {
                if t.space == self.space && t.folder == old {
                    t.folder.clone_from(&folder);
                }
            }
            self.collapsed[self.space].remove(&old);
        } else {
            self.items[i].pinned = false;
            self.items[i].folder = folder;
        }
        let space = self.space;
        self.items.sort_by(|a, b| {
            let key = |t: &Tab| (!t.pinned, t.space == space);
            key(a).cmp(&key(b)).then_with(|| {
                if a.space == space && b.space == space {
                    a.folder.cmp(&b.folder)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
        });
    }
    pub fn reorder(&mut self, id: u64, target: u64) {
        if id == target {
            return;
        }
        let from = self.index(id);
        let to = self.index(target);
        let mut t = self.items.remove(from);
        let peer = &self.items[self.index(target)];
        t.folder.clone_from(&peer.folder);
        t.pinned = peer.pinned;
        self.items.insert(to, t);
    }
    pub fn visible(&self) -> Vec<&Tab> {
        let mut seen = std::collections::HashSet::new();
        self.local()
            .filter(|t| {
                if t.folder.is_empty() || !self.collapsed[self.space].contains(&t.folder) {
                    return true;
                }
                if t.folder == self.current().folder {
                    return t.id == self.active;
                }
                seen.insert(&t.folder)
            })
            .collect()
    }
    pub fn local(&self) -> impl Iterator<Item = &Tab> {
        self.items.iter().filter(|t| t.space == self.space)
    }
    pub fn destination(&self, space: usize) -> Option<u64> {
        let mut choices = self.items.iter().filter(|t| t.space == space);
        choices
            .clone()
            .find(|t| t.id == self.last[space])
            .or_else(|| choices.next())
            .map(|t| t.id)
    }
    pub fn current(&self) -> &Tab {
        &self.items[self.index(self.active)]
    }
    pub fn relative(&self, step: isize) -> u64 {
        let ids: Vec<_> = self.local().map(|t| t.id).collect();
        let i = ids
            .iter()
            .position(|id| *id == self.active)
            .unwrap_or_default() as isize;
        ids[(i + step).rem_euclid(ids.len() as isize) as usize]
    }
    pub fn set_delay(&mut self, secs: u64) {
        self.db.set_option("delay", secs);
        self.delay = Duration::from_secs(secs);
        for i in 0..self.items.len() {
            if self.items[i].id != self.active && self.items[i].live().is_some() {
                self.arm(i, self.delay);
            }
        }
    }
    fn arm(&mut self, i: usize, delay: Duration) {
        let t = &mut self.items[i];
        // The hidden Servo context of a DRM tab has a different URL.
        // Never snapshot it over the native navigation target.
        if t.native() {
            return;
        }
        t.cancel();
        let (id, generation, proxy) = (t.id, t.generation, self.proxy.clone());
        // Timers own only IDs. WebView and GL resources stay on the window thread.
        t.timer = Some(self.runtime.spawn(async move {
            tokio::time::sleep(delay).await;
            if proxy.send_event(Event::Idle(id, generation)).is_ok() {
                // A hidden document may not answer the asynchronous scroll
                // query. Retry once without retaining a WebView. A successful
                // snapshot, selection or re-arm cancels this task and changes
                // the generation, so queued duplicates cannot close a live tab.
                tokio::time::sleep(Duration::from_secs(4)).await;
                let _ = proxy.send_event(Event::Idle(id, generation));
            }
        }));
    }
    pub fn select(&mut self, id: u64, build: impl FnOnce(Url) -> WebView) -> WebView {
        if self.active != 0 && self.active != id {
            let old = self.index(self.active);
            let v = self.items[old].live().unwrap();
            media_policy::background(v);
            v.set_focused(false);
            v.hide();
            if self.items[old].native() {
                // The host dropped the controller before select. Release the
                // return document too, without snapshotting it over the DRM URL.
                self.items[old].backend = TabEngineBackend::DormantDrm;
            } else {
                self.arm(old, self.delay);
            }
        }
        self.active = id;
        self.space = self.current().space;
        self.last[self.space] = id;
        let i = self.index(id);
        self.collapsed[self.space].remove(&self.items[i].folder);
        let t = &mut self.items[i];
        let returning = t.timer.is_some();
        t.cancel();
        if matches!(t.backend, TabEngineBackend::DormantDrm) {
            let view = build(Url::parse("about:blank").unwrap());
            view.set_focused(false);
            view.hide();
            t.backend = TabEngineBackend::NativeDrm(view);
        } else if t.live().is_none() {
            t.restore = self
                .db
                .position(id)
                .map_err(|e| eprintln!("Restore: {e}"))
                .ok();
            t.backend = TabEngineBackend::Servo(build(t.url.clone()));
            self.db.forget(id);
        }
        let v = t.live().unwrap();
        if t.native() {
            return v.clone();
        }
        if returning {
            media_policy::foreground(v);
        }
        v.show();
        v.clone()
    }
    pub fn remove(&mut self, id: u64) {
        let i = self.index(id);
        let mut t = self.items.remove(i);
        t.cancel();
        if self.active == id {
            // The host still owns the outgoing view until it installs the
            // successor. Detach it now so select() won't schedule an idle
            // snapshot or inject a background media listener into a dying page.
            if let Some(view) = t.live() {
                view.set_focused(false);
                view.hide();
            }
            self.active = 0;
        }
        let url = t.pending_url.unwrap_or(t.url);
        if url.as_str().len() <= 1_048_576 {
            if self.closed.len() >= 20 {
                self.closed.remove(0);
            }
            self.closed.push(Closed {
                space: t.space,
                url,
                home: t.home,
                pinned: t.pinned,
                folder: t.folder,
                index: i,
            });
        }
        self.db.forget(id);
    }
    pub fn navigate(&mut self, url: Url) {
        let i = self.index(self.active);
        let tab = &mut self.items[i];
        if tab.native() {
            let view = tab.live().unwrap().clone();
            tab.url = view
                .url()
                .unwrap_or_else(|| Url::parse("about:blank").unwrap());
            view.show();
            tab.backend = TabEngineBackend::Servo(view);
        }
        tab.restore = None;
        tab.home = false;
        let view = tab.live().unwrap();
        // A new browsing context must commit its initial blank document before LoadUrl.
        if tab.url.as_str() == "about:blank" && view.load_status() != LoadStatus::Complete {
            tab.pending_url = Some(url);
        } else {
            view.load(url);
            tab.pending_url = None;
        }
    }
    pub fn changed(&mut self, id: WebViewId, complete: bool) {
        let Some(i) = self.find(id) else { return };
        let t = &mut self.items[i];
        if t.native() {
            return;
        }
        let navigated = t.refresh();
        if t.id != self.active && (complete || navigated) {
            media_policy::background(t.live().unwrap());
        }
        if complete {
            if let Some(url) = t.pending_url.take() {
                t.live().unwrap().load(url);
                return;
            }
            if let Err(e) = self.db.visit(&t.url, &t.title) {
                eprintln!("History: {e}");
            }
            if let Some([x, y]) = t.restore.take() {
                t.live().unwrap().evaluate_javascript(
                    format!("window.scrollTo({{left:{x},top:{y},behavior:'instant'}})"),
                    |_| {},
                );
            }
        }
    }
    fn background(&self, id: u64, generation: u64) -> Option<usize> {
        self.items.iter().position(|t| {
            t.id == id
                && self.active != id
                && t.generation == generation
                && !t.native()
                && t.live().is_some()
        })
    }
    pub fn idle(&mut self, id: u64, generation: u64) {
        let Some(i) = self.background(id, generation) else {
            return;
        };
        let view = self.items[i].live().unwrap();
        if !matches!(
            view.load_status(),
            LoadStatus::Complete | LoadStatus::Stopped
        ) || view.url().is_none()
        {
            self.arm(i, Duration::from_secs(2));
            return;
        }
        let proxy = self.proxy.clone();
        let url = view.url().unwrap();
        view.evaluate_javascript("[window.scrollX,window.scrollY]", move |value| {
            let pos = match value {
                Ok(JSValue::Array(a)) => match a.as_slice() {
                    [JSValue::Number(x), JSValue::Number(y)] if x.is_finite() && y.is_finite() => {
                        Some([*x, *y])
                    }
                    _ => None,
                },
                _ => None,
            };
            let _ = proxy.send_event(Event::Snapshot(id, generation, url, pos));
        });
    }
    pub fn snapshot(&mut self, id: u64, generation: u64, url: Url, pos: Option<[f64; 2]>) {
        let Some(i) = self.background(id, generation) else {
            return;
        };
        let t = &mut self.items[i];
        t.refresh();
        if let Some(xy) = pos
            && t.url == url
            && t.restore.is_none()
            && t.pending_url.is_none()
            && matches!(
                t.live().unwrap().load_status(),
                LoadStatus::Complete | LoadStatus::Stopped
            )
        {
            match self.db.save(id, &url, &t.title, xy) {
                Ok(()) => {
                    t.cancel();
                    t.backend = TabEngineBackend::Hibernated;
                    return;
                }
                Err(e) => eprintln!("Snapshot: {e}"),
            }
        }
        // The tab already exhausted its idle delay. Retry transient failures
        // promptly, keeping the original URL and position checks intact.
        self.arm(i, self.delay.min(Duration::from_secs(4)));
    }
}
