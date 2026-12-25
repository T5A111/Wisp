use super::permissions::{Feature, Permissions, origin};
use super::{
    media_policy,
    storage::{SessionTab, Storage, persistable_session_url},
};
use crate::engine::delegate::{Event, Snapshot};
use crate::engine::sandbox;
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
    /// The tab whose page opened this one.
    pub opener: Option<u64>,
    /// Whether the page can still reach its opener. Unknown until inspected.
    linked: Option<bool>,
    pub space: usize,
    pub id: u64,
    pub title: String,
    pub pinned: bool,
    pub folder: String,
    /// A page Wisp draws itself.
    pub home: bool,
    /// Which one: the settings instead of the new tab page.
    pub settings: bool,
    pub icon: Option<crate::ui::favicon::Favicon>,
    pub url: Url,
    pub scroll: [f64; 2],
    pub protected: Option<String>,
    /// The page plays something with sound.
    pub audible: bool,
    /// The user silenced the tab.
    pub muted: bool,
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
    #[cfg(test)]
    pub fn hibernated(&self) -> bool {
        matches!(self.backend, TabEngineBackend::Hibernated)
    }
    pub fn native(&self) -> bool {
        matches!(
            self.backend,
            TabEngineBackend::NativeDrm(_) | TabEngineBackend::DormantDrm
        )
    }
    pub fn enter_native(&mut self, url: Url) {
        debug_assert!(crate::engine::router::stays(&url));
        if !self.native() {
            let Some(view) = self.live().cloned() else {
                return;
            };
            self.cancel();
            view.set_focused(false);
            view.hide();
            media_policy::pause(&view);
            self.backend = TabEngineBackend::NativeDrm(view);
            self.pending_url = None;
            self.restore = None;
            self.scroll = [0., 0.];
            self.protected = None;
            self.home = false;
            self.settings = false;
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
                "about" if self.settings => "設定".into(),
                "about" => "新增分頁".into(),
                "data" => "本機頁面".into(),
                _ => url.host_str().unwrap_or(url.as_str()).into(),
            });
        if url.origin() != self.url.origin() {
            self.icon = None;
        }
        if url.as_str() != "about:blank" {
            self.home = false;
            self.settings = false;
        }
        let changed = url != self.url;
        if changed {
            self.restore = None;
            self.scroll = [0., 0.];
            self.protected = None;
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
    pub settings: bool,
    pub pinned: bool,
    pub folder: String,
    pub index: usize,
}
pub struct Tabs {
    pub permissions: std::rc::Rc<Permissions>,
    pub downloads: super::downloads::Downloads,
    pub drm: std::rc::Rc<std::cell::Cell<bool>>,
    pub filter: std::rc::Rc<crate::engine::net_interceptor::Filter>,
    /// The current page is shown in another language.
    pub translated: bool,
    pub space: usize,
    pub last: [u64; 3],
    pub collapsed: [std::collections::HashSet<String>; SPACES.len()],
    pub closed: Vec<Closed>,
    pub items: Vec<Tab>,
    pub active: u64,
    pub recovery: Vec<SessionTab>,
    /// The tabs in `recovery` were left open on purpose and come back without asking.
    pub resume: bool,
    persist_enabled: bool,
    next: u64,
    pub db: Storage,
    pub delay: Duration,
    pub(crate) runtime: tokio::runtime::Runtime,
    proxy: EventLoopProxy<Event>,
}
impl Tabs {
    pub fn new(proxy: EventLoopProxy<Event>) -> Result<Self, Box<dyn std::error::Error>> {
        let db = Storage::open()?;
        let mut recovery = db.session_recovery().unwrap_or_default();
        let resume = recovery.is_empty();
        if resume {
            recovery = db.last_session().unwrap_or_default();
        }
        if db.option("resume_once") == Some(1) {
            db.set_option("resume_once", 0);
        }
        let persist_enabled = recovery.is_empty();
        if let Err(e) = db.mark_session_active() {
            eprintln!("Session: {e}");
        }
        let permissions = std::rc::Rc::new(Permissions::load(&db));
        let seconds = std::env::var("WISP_SLEEP_SECONDS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| db.option("delay"))
            .unwrap_or(300)
            .clamp(1, 86400);
        Ok(Self {
            permissions,
            downloads: Default::default(),
            drm: std::rc::Rc::new(std::cell::Cell::new(db.option("drm").unwrap_or(1) != 0)),
            translated: false,
            filter: std::rc::Rc::new(crate::engine::net_interceptor::Filter::load(
                db.option("block").unwrap_or(1) != 0,
                &db.text_option("allow-ads").unwrap_or_default(),
            )),
            items: vec![],
            space: 0,
            last: [0; 3],
            closed: vec![],
            collapsed: Default::default(),
            active: 0,
            resume: resume && !recovery.is_empty(),
            recovery,
            persist_enabled,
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
    pub fn persist_session(&self) {
        if !self.persist_enabled {
            return;
        }
        let rows: Vec<SessionTab> = self
            .items
            .iter()
            .filter(|t| !t.home && persistable_session_url(&t.url))
            .map(|t| SessionTab {
                space: t.space,
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                folder: t.folder.clone(),
                active: t.id == self.active,
                scroll: t.scroll,
            })
            .collect();
        if let Err(e) = self.db.save_session(&rows) {
            eprintln!("Session: {e}");
        }
    }
    /// `keep` the open tabs for the next start, if the user wants that.
    pub fn clean_shutdown(&mut self, keep: bool) {
        super::users::closing();
        self.persist_session();
        self.persist_enabled = false;
        if let Err(e) = self.db.mark_session_clean(keep) {
            eprintln!("Session: {e}");
        }
    }
    pub fn discard_recovery(&mut self) {
        self.recovery.clear();
        self.persist_enabled = true;
        self.persist_session();
    }
    pub fn restore_session(&mut self, build: impl FnOnce(Url) -> WebView) -> Option<WebView> {
        let saved = std::mem::take(&mut self.recovery);
        self.resume = false;
        if saved.is_empty() {
            self.discard_recovery();
            return None;
        }
        // Replace the initial untouched home tab so recovered tabs don't leave a spare blank tab.
        if self.items.len() == 1 && self.items[0].home {
            let mut old = self.items.remove(0);
            old.cancel();
            if let Some(view) = old.live() {
                view.set_focused(false);
                view.hide();
            }
            self.active = 0;
        }
        let active_idx = saved
            .iter()
            .position(|t| t.active)
            .unwrap_or(saved.len() - 1);
        let mut active_id = 0;
        let mut active_view = None;
        let mut build = Some(build);
        for (idx, entry) in saved.into_iter().enumerate() {
            let id = self.next;
            self.next += 1;
            let native = self.drm.get() && crate::engine::router::eligible(&entry.url);
            let title = if entry.title.is_empty() {
                entry
                    .url
                    .host_str()
                    .unwrap_or(entry.url.as_str())
                    .to_owned()
            } else {
                entry.title
            };
            if idx == active_idx {
                active_id = id;
                let make = build.take().unwrap();
                let view = if native {
                    let v = make(Url::parse("about:blank").unwrap());
                    v.set_focused(false);
                    v.hide();
                    v
                } else {
                    make(entry.url.clone())
                };
                active_view = Some(view.clone());
                let backend = if native {
                    TabEngineBackend::NativeDrm(view)
                } else {
                    TabEngineBackend::Servo(view)
                };
                self.items.push(Tab {
                    opener: None,
                    linked: None,
                    space: entry.space.min(SPACES.len() - 1),
                    id,
                    title,
                    url: entry.url,
                    pinned: entry.pinned,
                    folder: entry.folder,
                    home: false,
                    settings: false,
                    icon: None,
                    scroll: entry.scroll,
                    protected: None,
                    audible: false,
                    muted: false,
                    backend,
                    timer: None,
                    generation: 0,
                    pending_url: None,
                    restore: (!native && (entry.scroll[0] > 0. || entry.scroll[1] > 0.))
                        .then_some(entry.scroll),
                });
            } else {
                let backend = if native {
                    TabEngineBackend::DormantDrm
                } else {
                    if let Err(e) = self.db.save(id, &entry.url, &title, entry.scroll) {
                        eprintln!("Restore snapshot: {e}");
                    }
                    TabEngineBackend::Hibernated
                };
                self.items.push(Tab {
                    opener: None,
                    linked: None,
                    space: entry.space.min(SPACES.len() - 1),
                    id,
                    title,
                    url: entry.url,
                    pinned: entry.pinned,
                    folder: entry.folder,
                    home: false,
                    settings: false,
                    icon: None,
                    scroll: entry.scroll,
                    protected: None,
                    audible: false,
                    muted: false,
                    backend,
                    timer: None,
                    generation: 0,
                    pending_url: None,
                    restore: None,
                });
            }
        }
        self.active = active_id;
        self.space = self.current().space;
        self.last[self.space] = active_id;
        self.persist_enabled = true;
        self.persist_session();
        active_view
    }
    pub fn capture_scroll(&self, id: u64) {
        let Some(t) = self.items.iter().find(|t| t.id == id) else {
            return;
        };
        if t.home || t.native() {
            return;
        }
        let Some(view) = t.live() else { return };
        if view.load_status() == LoadStatus::Started {
            return;
        }
        let Some(url) = view.url() else { return };
        if !persistable_session_url(&url) {
            return;
        }
        let proxy = self.proxy.clone();
        let script = when_loaded(view, "[window.scrollX,window.scrollY]", "null");
        view.evaluate_javascript(script, move |value| {
            if let Ok(JSValue::Array(a)) = value
                && let [JSValue::Number(x), JSValue::Number(y)] = a.as_slice()
                && x.is_finite()
                && y.is_finite()
            {
                let _ = proxy.send_event(Event::Scroll(id, url, [x.max(0.), y.max(0.)]));
            }
        });
    }
    pub fn record_scroll(&mut self, id: u64, url: Url, xy: [f64; 2]) {
        if let Some(t) = self.items.iter_mut().find(|t| t.id == id && t.url == url)
            && t.scroll != xy
        {
            t.scroll = xy;
            self.persist_session();
        }
    }
    pub fn download(&mut self, url: Url) {
        self.downloads.start(&self.runtime, url);
    }
    pub fn save(&mut self, download: net::wisp_downloads::Download) {
        self.downloads.accept(&self.runtime, download);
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
            opener: None,
            linked: None,
            space: self.space,
            id,
            title: "新增分頁".into(),
            url,
            pinned: false,
            folder: String::new(),
            home: false,
            settings: false,
            icon: None,
            scroll: [0., 0.],
            protected: None,
            audible: false,
            muted: false,
            backend: TabEngineBackend::Servo(v),
            timer: None,
            generation: 0,
            pending_url: None,
            restore: None,
        });
        self.persist_session();
        id
    }
    pub fn pin(&mut self, id: u64) {
        let i = self.index(id);
        self.items[i].pinned ^= true;
        self.items[i].folder.clear();
        self.items.sort_by_key(|t| !t.pinned);
        self.persist_session();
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
        self.persist_session();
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
        self.persist_session();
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
    /// A finished sign-in window returns to the page that opened it.
    pub fn successor(&self, id: u64) -> u64 {
        self.items[self.index(id)]
            .opener
            .filter(|opener| self.items.iter().any(|t| t.id == *opener))
            .unwrap_or_else(|| self.relative(1))
    }
    /// A page may be waiting for a message from a window it opened. Links
    /// opened without an opener stop counting after their first inspection.
    fn awaits_popup(&self, id: u64) -> bool {
        self.items
            .iter()
            .any(|t| t.opener == Some(id) && t.live().is_some() && t.linked != Some(false))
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
            let old_id = self.active;
            let old = self.index(old_id);
            if !self.items[old].native() {
                self.capture_scroll(old_id);
            }
            let v = self.items[old].live().unwrap();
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
        t.cancel();
        t.protected = None;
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
            let view = build(t.url.clone());
            if t.muted {
                sandbox::silence(view.id(), true);
            }
            t.backend = TabEngineBackend::Servo(view);
            self.db.forget(id);
        }
        let v = t.live().unwrap().clone();
        let native = t.native();
        self.persist_session();
        if native {
            return v;
        }
        v.show();
        v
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
        if t.muted
            && let Some(view) = t.live()
        {
            sandbox::silence(view.id(), false);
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
                settings: t.settings,
                pinned: t.pinned,
                folder: t.folder,
                index: i,
            });
        }
        self.db.forget(id);
        self.persist_session();
    }
    /// Silence a tab, or stop doing so. The native view is the caller's to change.
    pub fn mute(&mut self, id: u64) -> bool {
        let i = self.index(id);
        let tab = &mut self.items[i];
        tab.muted = !tab.muted;
        if let Some(view) = tab.live() {
            sandbox::silence(view.id(), tab.muted);
        }
        tab.muted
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
        tab.scroll = [0., 0.];
        tab.protected = None;
        tab.home = false;
        tab.settings = false;
        let view = tab.live().unwrap();
        // A new browsing context must commit its initial blank document before LoadUrl.
        if tab.url.as_str() == "about:blank" && view.load_status() != LoadStatus::Complete {
            tab.pending_url = Some(url);
        } else {
            view.load(url);
            tab.pending_url = None;
        }
        self.persist_session();
    }
    pub fn changed(&mut self, id: WebViewId, complete: bool) {
        let Some(i) = self.find(id) else { return };
        let t = &mut self.items[i];
        if t.native() {
            return;
        }
        let navigated = t.refresh();
        if complete {
            if let Some(url) = t.pending_url.take() {
                t.live().unwrap().load(url);
                return;
            }
            if !super::private::on()
                && let Err(e) = self.db.visit(&t.url, &t.title)
            {
                eprintln!("History: {e}");
            }
            if let Some([x, y]) = t.restore.take() {
                t.live().unwrap().evaluate_javascript(
                    format!("window.scrollTo({{left:{x},top:{y},behavior:'instant'}})"),
                    |_| {},
                );
            }
        }
        if complete || navigated {
            self.persist_session();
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
    pub fn idle(&mut self, id: u64, generation: u64, ime_owner: Option<WebViewId>) {
        let Some(i) = self.background(id, generation) else {
            return;
        };
        let view = self.items[i].live().unwrap();
        if ime_owner == Some(view.id()) {
            self.items[i].protected = Some("ime".into());
            self.arm(i, self.delay);
            return;
        }
        // A hibernated page could no longer deliver its notifications.
        let notifies =
            view.url().as_ref().and_then(origin).is_some_and(|site| {
                self.permissions.get(&site, Feature::Notifications) == Some(true)
            });
        if notifies {
            self.items[i].protected = Some("notifications".into());
            self.arm(i, self.delay);
            return;
        }
        if self.awaits_popup(id) {
            self.items[i].protected = Some("popup".into());
            self.arm(i, self.delay);
            return;
        }
        if view.load_status() == LoadStatus::Started || view.url().is_none() {
            self.arm(i, Duration::from_secs(2));
            return;
        }
        let proxy = self.proxy.clone();
        let url = view.url().unwrap();
        let script = when_loaded(
            view,
            "(()=>{const f=window[Symbol.for('wisp.tabGuard.inspect')];if(typeof f==='function')return f();return [false,0,0,'missing_guard'];})()",
            "[false,NaN,NaN,'loading']",
        );
        view.evaluate_javascript(script, move |value| {
            let snap = parse_snapshot(value);
            let _ = proxy.send_event(Event::Snapshot(id, generation, url, snap));
        });
    }
    pub fn snapshot(&mut self, id: u64, generation: u64, url: Url, mut snap: Snapshot) {
        let Some(i) = self.background(id, generation) else {
            return;
        };
        if snap.ok {
            let linked = snap.reasons.iter().any(|r| r == "popup");
            self.items[i].linked = Some(linked);
            let opener = self.items[i].opener;
            if !self
                .items
                .iter()
                .any(|t| Some(t.id) == opener && t.live().is_some())
            {
                snap.reasons.retain(|r| r != "popup");
            }
        }
        let t = &mut self.items[i];
        t.refresh();
        let mut scroll_changed = false;
        if let Some(xy) = snap.scroll
            && t.url == url
            && t.scroll != xy
        {
            t.scroll = xy;
            scroll_changed = true;
        }
        if !snap.ok {
            // Conservative policy: if page state cannot be reliably inspected, do not hibernate.
            t.protected = Some(if snap.reasons.is_empty() {
                "unknown".into()
            } else {
                snap.reasons.join(",")
            });
            self.arm(i, self.delay.min(Duration::from_secs(4)));
            return;
        }
        if !snap.reasons.is_empty() {
            t.protected = Some(snap.reasons.join(","));
            if scroll_changed {
                self.persist_session();
            }
            self.arm(i, self.delay);
            return;
        }
        if let Some(xy) = snap.scroll
            && t.url == url
            && t.restore.is_none()
            && t.pending_url.is_none()
            && t.live().unwrap().load_status() != LoadStatus::Started
        {
            match self.db.save(id, &url, &t.title, xy) {
                Ok(()) => {
                    t.cancel();
                    t.protected = None;
                    t.backend = TabEngineBackend::Hibernated;
                    t.audible = false;
                    self.persist_session();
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

/// Going back before the next page has finished loading revives the previous
/// document without another `Complete` status, so an unfinished status is
/// checked against the document itself.
fn when_loaded(view: &WebView, script: &str, otherwise: &str) -> String {
    match view.load_status() {
        LoadStatus::Complete | LoadStatus::Stopped => script.to_owned(),
        _ => format!("document.readyState==='complete'?{script}:{otherwise}"),
    }
}

fn parse_snapshot(value: Result<JSValue, libservo::JavaScriptEvaluationError>) -> Snapshot {
    let Ok(JSValue::Array(items)) = value else {
        return Snapshot {
            scroll: None,
            reasons: vec!["eval_error".into()],
            ok: false,
        };
    };
    let [
        JSValue::Boolean(ok),
        JSValue::Number(x),
        JSValue::Number(y),
        JSValue::String(reasons_csv),
    ] = items.as_slice()
    else {
        return Snapshot {
            scroll: None,
            reasons: vec!["parse_error".into()],
            ok: false,
        };
    };
    let scroll = (x.is_finite() && y.is_finite()).then_some([x.max(0.), y.max(0.)]);
    let reasons = reasons_csv
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    Snapshot {
        scroll,
        reasons,
        ok: *ok && scroll.is_some(),
    }
}
