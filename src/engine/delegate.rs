use super::prompts::{Grant, Kind, Prompts};
use crate::browser::permissions::{Feature, Permissions, origin};
use libservo::{CreateNewWebViewRequest, LoadStatus, WebViewId};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    cell::{Cell, RefCell},
    rc::Weak,
};

use libservo::{EventLoopWaker, ServoDelegate, ServoError, WebView, WebViewDelegate};
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub scroll: Option<[f64; 2]>,
    pub reasons: Vec<String>,
    pub ok: bool,
}

#[derive(Debug)]
pub enum Event {
    Route(WebViewId, url::Url),
    /// A link in the native view wants a window of its own.
    NativeOpen(u64, url::Url),
    /// Sound in the native view began or ended.
    NativeSound(u64, bool),
    /// Bookmarks were read or a folder was chosen.
    Library(super::servo_host::library::Outcome),
    /// A page began or ended to play something with sound.
    Sound(WebViewId, bool),
    /// Something changed about a new version of Wisp.
    Updated,
    /// A report was kept in this folder, or why not.
    Reported(Result<std::path::PathBuf, String>),
    /// The user opened a script to install, and what was fetched.
    ScriptFound(url::Url),
    ScriptFetched(Result<Box<crate::browser::scripts::Offer>, String>),
    /// Something about the translation of pages.
    #[cfg(windows)]
    Translate(super::translate::Step),
    /// The ad rules were fetched, or why not.
    Rules(Result<(), String>),
    /// This version has run for a while.
    Proven,
    /// Another start of Wisp brings an address, or only looks for this window.
    Open(Option<url::Url>, tokio::sync::oneshot::Sender<()>),
    Native(u64, url::Url),
    Wake,
    Created,
    Context(WebViewId, Option<url::Url>, Option<url::Url>),
    Peek(WebViewId, url::Url),
    Found(WebViewId, u64, String),
    Icon(WebViewId),
    Closed(WebViewId),
    Changed(WebViewId, bool),
    Idle(u64, u64),
    Snapshot(u64, u64, url::Url, Snapshot),
    Scroll(u64, url::Url, [f64; 2]),
    Repaint(std::time::Instant),
    Download(net::wisp_downloads::Download),
    Picked(u64, Option<Vec<std::path::PathBuf>>),
    Notified(WebViewId),
    Fullscreen(WebViewId, super::film::Change),
    NativeFullscreen(u64, bool),
    /// Playback started or stopped in a page.
    Media(WebViewId),
    Watching(WebViewId, bool),
    /// A page asked to be printed.
    #[cfg(windows)]
    PrintPage(WebViewId),
    #[cfg(windows)]
    Print(u64, super::print::Step),
    /// Print an open PDF document of this page.
    #[cfg(windows)]
    PrintSheets(WebViewId, Arc<super::pdf::Sheets>),
    /// A page asked for a decryption module and then played nothing.
    Protected(WebViewId),
    /// A step of making or reading a backup ended.
    Backup(crate::browser::backup::Outcome),
    /// Something about the synchronization changed.
    #[cfg(windows)]
    Sync(crate::browser::sync::Report),
    /// A new document began to load.
    Started(WebViewId),
    /// Text entry began. True for a password.
    Typing(WebViewId, bool),
    #[cfg(windows)]
    Fillable(WebViewId, Vec<String>),
    #[cfg(windows)]
    Submitted(WebViewId, super::logins::Login),
    #[cfg(windows)]
    SignedIn(WebViewId),
    /// A page was sent a name without a password.
    #[cfg(windows)]
    Named(WebViewId, String),
    Disconnected,
}

#[derive(Clone)]
pub struct Waker {
    pub(crate) proxy: EventLoopProxy<Event>,
    pending: Arc<AtomicBool>,
}

impl Waker {
    pub fn new(proxy: EventLoopProxy<Event>) -> Self {
        Self {
            proxy,
            pending: Arc::default(),
        }
    }

    pub fn acknowledge(&self) {
        // Clear before pumping so events arriving during the pump get another turn.
        self.pending.store(false, Ordering::Release);
    }
}

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            let _ = self.proxy.send_event(Event::Wake);
        }
    }
}

pub struct Delegate {
    pub redraw_pending: Cell<bool>,
    #[cfg(test)]
    pub redraw_counts: Cell<(u64, u64)>,
    #[cfg(test)]
    pub unbatched: bool,
    pub main_dirty: Cell<bool>,
    pub side_dirty: Cell<bool>,
    pub secondary: Cell<Option<WebViewId>>,
    pub drm: std::rc::Rc<Cell<bool>>,
    pub filter: std::rc::Rc<super::net_interceptor::Filter>,
    pub primary: Weak<libservo::OffscreenRenderingContext>,
    pub active: Cell<Option<WebViewId>>,
    pub pending: Weak<RefCell<Vec<(WebView, WebViewId)>>>,
    pub prompts: RefCell<Prompts>,
    pub troubles: super::report::Troubles,
    pub files: super::files::Files,
    pub permissions: std::rc::Rc<Permissions>,
    pub location: std::rc::Rc<super::location::Location>,
    pub clipboard: std::rc::Rc<super::clipboard::PageClipboard>,

    pub window: Weak<Window>,
    pub waker: Waker,
    pub ime: std::cell::Cell<
        Option<(
            WebViewId,
            libservo::EmbedderControlId,
            libservo::DeviceIntRect,
        )>,
    >,
}

impl Delegate {
    pub fn shows(&self, id: WebViewId) -> bool {
        self.active.get() == Some(id) || self.secondary.get() == Some(id)
    }
    /// Decide a permission from what the user chose earlier, or ask. Pages in
    /// the background are refused, because nobody can see what they ask for.
    fn permit(&self, view: WebView, feature: Feature, grant: Grant) {
        let Some(site) = view.url().as_ref().and_then(origin) else {
            return;
        };
        match (self.permissions.get(&site, feature), grant) {
            (Some(true), Grant::Servo(request)) => request.allow(),
            (None | Some(true), grant) if self.shows(view.id()) => {
                self.ask(view, Kind::Permission { feature, grant });
            }
            _ => {}
        }
    }
    pub(super) fn ask_to_read(&self, view: WebView, request: libservo::StringRequest) {
        self.permit(view, Feature::Clipboard, Grant::Paste(request));
    }
    /// Background requests wait until the user returns to their tab.
    fn ask(&self, view: WebView, kind: Kind) {
        let source = match view.url() {
            Some(url) if url.has_host() => url.origin().ascii_serialization(),
            _ => "此網頁".into(),
        };
        if self.prompts.borrow_mut().push(view.id(), source, kind) {
            self.notify_new_frame_ready(view);
        }
    }
}

impl ServoDelegate for Delegate {
    fn notify_error(&self, error: ServoError) {
        eprintln!("Servo: {error:?}");
        if matches!(error, ServoError::LostConnectionWithBackend) {
            let _ = self.waker.proxy.send_event(Event::Disconnected);
        }
    }
}

impl WebViewDelegate for Delegate {
    fn load_web_resource(&self, view: WebView, load: libservo::WebResourceLoad) {
        let request = load.request();
        // Only top-level GETs can cross engines. Never replay a form body,
        // frame load or subresource as a top-level navigation.
        if self.drm.get()
            && request.is_for_main_frame
            && request.method.as_str() == "GET"
            && self.active.get() == Some(view.id())
            && super::router::eligible(request.url.as_url())
        {
            let url = request.url.as_url().clone();
            if self
                .waker
                .proxy
                .send_event(Event::Route(view.id(), url.clone()))
                .is_ok()
            {
                load.intercept(libservo::WebResourceResponse::new(url))
                    .cancel();
                return;
            }
        }
        if request.is_for_main_frame
            && request.method.as_str() == "GET"
            && crate::browser::scripts::is_script(request.url.as_url())
        {
            let url = request.url.as_url().clone();
            let found = Event::ScriptFound(url.clone());
            if self.waker.proxy.send_event(found).is_ok() {
                let response = libservo::WebResourceResponse::new(url);
                load.intercept(response).cancel();
                return;
            }
        }
        if !request.is_for_main_frame
            && self.filter.enabled.get()
            && let Some(site) = view.url()
            && self.filter.blocks(
                &site,
                request.referrer_url.as_ref().map_or(&site, |u| u.as_url()),
                request.url.as_url(),
                &request.destination,
                request.method.as_str(),
            )
        {
            let url = request.url.as_url();
            self.troubles.add(view.id(), &format!("blocked: {url}"));
            let response = libservo::WebResourceResponse::new(url.clone());
            load.intercept(response).cancel();
            return;
        }
        #[cfg(test)]
        // Test-only control group: suppress video bytes, keeping page scripts,
        // layout, and other requests on their ordinary paths.
        if load.request().destination == content_security_policy::Destination::Video
            && std::env::var_os("WISP_TEST_NO_VIDEO46").is_some()
        {
            let response = libservo::WebResourceResponse::new(load.request().url.as_url().clone());
            load.intercept(response).cancel();
            println!("Media46 video request cancelled");
            return;
        }
        // Observe only the public test sites. Drop the responder immediately
        // to continue the original request without retaining URLs or headers.
        #[cfg(test)]
        if std::env::var_os("WISP_TEST_SITE").is_some() {
            let request = load.request();
            if let Some(host) = request.url.host_str()
                && (host.ends_with(".ytimg.com")
                    || host.ends_with(".githubassets.com")
                    || host.ends_with(".googleusercontent.com"))
            {
                println!("Resource {host} {:?}", request.destination);
            }
        }
    }

    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        if let Some(queue) = self.pending.upgrade()
            && let Some(ctx) = self.primary.upgrade()
        {
            let mut builder = request.builder(ctx);
            if let Some(manager) = parent.user_content_manager() {
                builder = builder.user_content_manager(manager);
            }
            let child = builder
                .delegate(parent.delegate())
                .clipboard_delegate(self.clipboard.clone())
                .geolocation_delegate(self.location.clone())
                .hidpi_scale_factor(parent.hidpi_scale_factor())
                .build();
            queue.borrow_mut().push((child, parent.id()));
            let _ = self.waker.proxy.send_event(Event::Created);
        }
    }
    fn notify_closed(&self, view: WebView) {
        let _ = self.waker.proxy.send_event(Event::Closed(view.id()));
    }
    fn request_permission(&self, view: WebView, request: libservo::PermissionRequest) {
        let feature = match request.feature() {
            libservo::PermissionFeature::Geolocation => Feature::Location,
            libservo::PermissionFeature::Notifications => Feature::Notifications,
            _ => return request.deny(),
        };
        self.permit(view, feature, Grant::Servo(request));
    }
    fn show_notification(&self, view: WebView, notice: libservo::Notification) {
        let Some(site) = view.url().as_ref().and_then(origin) else {
            return;
        };
        // A page keeps an earlier answer until it is reloaded.
        if self.permissions.get(&site, Feature::Notifications) != Some(true) {
            return;
        }
        let (proxy, id) = (self.waker.proxy.clone(), view.id());
        super::notify::show(
            super::notify::Notice {
                title: notice.title,
                body: notice.body,
                site,
                tag: notice.tag,
                silent: notice.silent == Some(true),
            },
            move || {
                let _ = proxy.send_event(Event::Notified(id));
            },
        );
    }
    fn notify_media_session_event(&self, view: WebView, event: libservo::MediaSessionEvent) {
        if matches!(event, libservo::MediaSessionEvent::PlaybackStateChange(_)) {
            let _ = self.waker.proxy.send_event(Event::Media(view.id()));
        }
    }
    fn notify_fullscreen_state_changed(&self, view: WebView, on: bool) {
        let change = if on {
            super::film::Change::Asked
        } else {
            super::film::Change::Left
        };
        let _ = self
            .waker
            .proxy
            .send_event(Event::Fullscreen(view.id(), change));
    }
    fn notify_load_status_changed(&self, view: WebView, status: LoadStatus) {
        if status == LoadStatus::Started {
            self.prompts.borrow_mut().new_document(view.id());
            self.troubles.forget(view.id());
            let _ = self.waker.proxy.send_event(Event::Started(view.id()));
        }
        if status == LoadStatus::Complete {
            let _ = self.waker.proxy.send_event(Event::Changed(view.id(), true));
        }
    }
    fn show_console_message(
        &self,
        view: WebView,
        level: libservo::ConsoleLogLevel,
        message: String,
    ) {
        use libservo::ConsoleLogLevel::{Error, Warn};
        if matches!(level, Error | Warn) {
            self.troubles.add(view.id(), &message);
        }
    }
    fn notify_favicon_changed(&self, view: WebView) {
        let _ = self.waker.proxy.send_event(Event::Icon(view.id()));
    }
    fn request_authentication(&self, view: WebView, request: libservo::AuthenticationRequest) {
        self.ask(
            view,
            Kind::Auth {
                request,
                user: String::new(),
                password: Default::default(),
            },
        );
    }
    fn show_embedder_control(&self, view: WebView, control: libservo::EmbedderControl) {
        // The page's script thread waits for an answer to a simple dialog.
        let control = match control {
            #[cfg(windows)]
            libservo::EmbedderControl::SimpleDialog(libservo::SimpleDialog::Alert(alert))
                if alert.message() == super::print::MESSAGE =>
            {
                alert.confirm();
                if self.shows(view.id()) {
                    let _ = self.waker.proxy.send_event(Event::PrintPage(view.id()));
                }
                return;
            }
            #[cfg(windows)]
            libservo::EmbedderControl::SimpleDialog(libservo::SimpleDialog::Alert(alert))
                if alert.message() == super::router::MESSAGE =>
            {
                alert.confirm();
                let _ = self.waker.proxy.send_event(Event::Protected(view.id()));
                return;
            }
            libservo::EmbedderControl::SimpleDialog(dialog) => {
                let value = match &dialog {
                    libservo::SimpleDialog::Prompt(p) => p.current_value().to_owned(),
                    _ => String::new(),
                };
                return self.ask(view, Kind::Dialog { dialog, value });
            }
            other => other,
        };
        if !self.shows(view.id()) {
            return;
        }
        if let libservo::EmbedderControl::ContextMenu(menu) = &control {
            let info = menu.element_info();
            let _ = self.waker.proxy.send_event(Event::Context(
                view.id(),
                info.link_url.clone(),
                info.image_url.clone(),
            ));
        }
        match control {
            libservo::EmbedderControl::InputMethod(input) => {
                self.ime
                    .set(Some((view.id(), input.id(), input.position())));
                let secret = input.input_method_type() == libservo::InputMethodType::Password;
                if self.active.get() == Some(view.id()) {
                    let event = Event::Typing(view.id(), secret);
                    let _ = self.waker.proxy.send_event(event);
                }
                self.notify_new_frame_ready(view);
            }
            libservo::EmbedderControl::SelectElement(select) => self.ask(
                view,
                Kind::Select {
                    id: select.id(),
                    select,
                    highlight: None,
                },
            ),
            libservo::EmbedderControl::FilePicker(picker) => {
                if let Some(window) = self.window.upgrade() {
                    self.files.ask(&view, picker, &window, &self.waker.proxy);
                }
            }
            _ => {}
        }
    }
    fn hide_embedder_control(&self, view: WebView, id: libservo::EmbedderControlId) {
        self.prompts.borrow_mut().hide(id);
        if self
            .ime
            .get()
            .is_some_and(|(owner, active, _)| owner == view.id() && active == id)
        {
            self.ime.set(None);
            self.notify_new_frame_ready(view);
        }
    }
    fn notify_cursor_changed(&self, view: WebView, _: libservo::Cursor) {
        self.notify_new_frame_ready(view);
    }
    fn notify_animating_changed(&self, view: WebView, _animating: bool) {
        // Start promptly and paint the final state. Never re-enter Servo
        // from a paint callback. The visible-view filter also covers Peek.
        self.notify_new_frame_ready(view);
    }
    fn notify_new_frame_ready(&self, view: WebView) {
        if self.active.get() == Some(view.id()) {
            self.main_dirty.set(true);
        } else if self.secondary.get() == Some(view.id()) {
            self.side_dirty.set(true);
        } else {
            return;
        }
        // Both panes share one window. Keep both dirty flags, but ask winit
        // only once until it delivers RedrawRequested. Never suppress Wake.
        let pending = self.redraw_pending.replace(true);
        #[cfg(test)]
        let pending = {
            let (calls, duplicates) = self.redraw_counts.get();
            self.redraw_counts
                .set((calls + 1, duplicates + u64::from(pending)));
            pending && !self.unbatched
        };
        if !pending && let Some(window) = self.window.upgrade() {
            window.request_redraw();
        }
    }

    fn notify_url_changed(&self, view: WebView, url: url::Url) {
        // Redirects do not pass through load_web_resource.
        if self.drm.get() && self.active.get() == Some(view.id()) && super::router::eligible(&url) {
            let _ = self.waker.proxy.send_event(Event::Route(view.id(), url));
        }
        let _ = self
            .waker
            .proxy
            .send_event(Event::Changed(view.id(), false));
        self.notify_new_frame_ready(view);
    }
    fn notify_history_changed(&self, view: WebView, _: Vec<url::Url>, _: usize) {
        self.notify_new_frame_ready(view);
    }
    fn notify_page_title_changed(&self, view: WebView, title: Option<String>) {
        let _ = self
            .waker
            .proxy
            .send_event(Event::Changed(view.id(), false));
        if self.active.get() != Some(view.id()) {
            return;
        }
        if let Some(window) = self.window.upgrade() {
            window.request_redraw();
            use crate::browser::users;
            window.set_title(&title.map_or_else(users::caption, |t| users::title(&t)));
        }
    }
}
