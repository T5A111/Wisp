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

#[derive(Debug)]
pub enum Event {
    Route(WebViewId, url::Url),
    Native(u64, url::Url),
    Wake,
    Created,
    Context(WebViewId, Option<url::Url>, Option<url::Url>),
    Peek(WebViewId, url::Url),
    Found(WebViewId, u64, String),
    Icon(WebViewId),
    Closed(WebViewId),
    Changed(WebViewId, bool),
    Playing(WebViewId),
    Idle(u64, u64),
    Snapshot(u64, u64, url::Url, Option<[f64; 2]>),
    Repaint(std::time::Instant),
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
    pub pending: Weak<RefCell<Vec<WebView>>>,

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
            let response = libservo::WebResourceResponse::new(request.url.as_url().clone());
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
                .hidpi_scale_factor(parent.hidpi_scale_factor())
                .build();
            queue.borrow_mut().push(child);
            let _ = self.waker.proxy.send_event(Event::Created);
        }
    }
    fn notify_closed(&self, view: WebView) {
        let _ = self.waker.proxy.send_event(Event::Closed(view.id()));
    }
    fn notify_media_session_event(&self, view: WebView, event: libservo::MediaSessionEvent) {
        if matches!(
            event,
            libservo::MediaSessionEvent::PlaybackStateChange(
                libservo::MediaSessionPlaybackState::Playing
            )
        ) && self.active.get() != Some(view.id())
            && self.secondary.get() != Some(view.id())
        {
            let _ = self.waker.proxy.send_event(Event::Playing(view.id()));
        }
    }
    fn notify_load_status_changed(&self, view: WebView, status: LoadStatus) {
        if status == LoadStatus::Complete {
            let _ = self.waker.proxy.send_event(Event::Changed(view.id(), true));
        }
    }
    fn notify_favicon_changed(&self, view: WebView) {
        let _ = self.waker.proxy.send_event(Event::Icon(view.id()));
    }
    fn show_embedder_control(&self, view: WebView, control: libservo::EmbedderControl) {
        if self.active.get() != Some(view.id()) && self.secondary.get() != Some(view.id()) {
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
        if let libservo::EmbedderControl::InputMethod(input) = control {
            self.ime
                .set(Some((view.id(), input.id(), input.position())));
            self.notify_new_frame_ready(view);
        }
    }
    fn hide_embedder_control(&self, view: WebView, id: libservo::EmbedderControlId) {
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

    fn notify_url_changed(&self, view: WebView, _: url::Url) {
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
            window.set_title(&title.map_or_else(|| "Wisp".into(), |t| format!("{t} — Wisp")));
        }
    }
}
