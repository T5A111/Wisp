use super::delegate::Event;
use crate::browser::tab_manager::Tabs;
use crate::ui::panes::PaneLayout;
use crate::ui::{
    chrome_overlay::{Action, Chrome},
    layout::Viewport,
};
use libservo::{
    KeyState, KeyboardEvent, Location, MouseButton as ServoButton, MouseButtonAction,
    MouseButtonEvent, MouseLeftViewportEvent, MouseMoveEvent, OffscreenRenderingContext,
};
use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;
use std::{collections::HashSet, time::Instant};
use winit::{
    event::{ElementState, KeyEvent, MouseButton, WindowEvent},
    event_loop::ControlFlow,
    keyboard::{Key, KeyCode, KeyLocation, PhysicalKey},
    window::ResizeDirection,
};

use euclid::Scale;
use libservo::{
    DevicePoint, InputEvent, Modifiers, RenderingContext, Servo, ServoBuilder, WebView,
    WebViewBuilder, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use url::Url;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::MouseScrollDelta;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

use super::delegate::{Delegate, Waker};

struct Secondary {
    view: WebView,
    content: Rc<OffscreenRenderingContext>,
    layout: PaneLayout,
    ratio: f32,
    focused: bool,
}
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct LoopStats {
    calls: u64,
    total_us: u128,
    max_us: u128,
    over_50ms: u64,
}

#[cfg(test)]
impl LoopStats {
    fn record(cell: &std::cell::Cell<Self>, start: Instant) {
        let us = start.elapsed().as_micros();
        let mut s = cell.get();
        s.calls += 1;
        s.total_us += us;
        s.max_us = s.max_us.max(us);
        s.over_50ms += u64::from(us >= 50_000);
        cell.set(s);
    }
}

#[cfg(test)]
#[path = "gpu_probe.rs"]
mod gpu_probe;

pub struct ServoHost {
    #[cfg(test)]
    gpu_probe: Option<gpu_probe::Probe>,
    #[cfg(test)]
    direct_copy: bool,
    native: Option<super::drm_host::DrmHost>,
    mount_token: u64,
    secondary: Option<Secondary>,
    capture_side: bool,
    skip_release: bool,
    // Fields drop in declaration order. Servo shuts down while the surfman
    // surface and its native window are still valid on the event-loop thread.
    chrome: Chrome,
    delegate: Rc<Delegate>,
    page_ime: bool,
    view: WebView,
    tabs: Tabs,
    pending: Rc<RefCell<Vec<WebView>>>,
    exiting: bool,
    content: Rc<OffscreenRenderingContext>,
    viewport: Viewport,
    repaint: Option<Instant>,
    animation_due: Option<Instant>,
    occluded: bool,
    suspended: bool,
    capture: Option<bool>,
    shortcuts: HashSet<KeyCode>,
    site_content: Rc<libservo::UserContentManager>,
    #[cfg(test)]
    page_paints: usize,
    #[cfg(test)]
    pub(crate) wake_pumps: usize,
    #[cfg(test)]
    animation_fallbacks: usize,
    #[cfg(test)]
    ui_redraws: usize,
    #[cfg(test)]
    pump_stats: std::cell::Cell<LoopStats>,
    #[cfg(test)]
    draw_stats: std::cell::Cell<LoopStats>,
    servo: Servo,
    // Keep exclusive ownership until Servo finishes flushing this profile.
    _profile_lock: Option<std::fs::File>,
    context: Rc<WindowRenderingContext>,
    window: Rc<Window>,
    cursor: DevicePoint,
    drawable: bool,
    pub modifiers: ModifiersState,
}

impl ServoHost {
    pub fn new(events: &ActiveEventLoop, waker: Waker, url: Url) -> Result<Self, Box<dyn Error>> {
        let attrs = Window::default_attributes()
            .with_title("Wisp")
            .with_decorations(false)
            .with_min_inner_size(LogicalSize::new(560, 400))
            .with_inner_size(LogicalSize::new(1200, 800));
        #[cfg(windows)]
        let attrs = {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round)
        };
        let window = Rc::new(events.create_window(attrs)?);
        let size = window.inner_size();
        let context = Rc::new(
            WindowRenderingContext::new(
                events.display_handle()?,
                window.window_handle()?,
                PhysicalSize::new(size.width.max(1), size.height.max(1)),
            )
            .map_err(|e| format!("Cannot create surfman surface: {e:?}"))?,
        );
        context
            .make_current()
            .map_err(|e| format!("Cannot activate GL context: {e:?}"))?;
        #[cfg(test)]
        if std::env::var_os("WISP_TEST_GPU46").is_some() {
            use egui_glow::glow::{HasContext, RENDERER, VENDOR, VERSION};
            let gl = context.glow_gl_api();
            // SAFETY: make_current succeeded on this event thread. The surfman
            // context stays alive and current for all three GL string queries.
            unsafe {
                println!(
                    "GPU vendor={} renderer={} version={}",
                    gl.get_parameter_string(VENDOR),
                    gl.get_parameter_string(RENDERER),
                    gl.get_parameter_string(VERSION)
                );
            }
        }
        let mut chrome = Chrome::new(events, &window, &context);
        let proxy = waker.proxy.clone();
        chrome
            .gui
            .egui_ctx
            .set_request_repaint_callback(move |info| {
                if let Some(t) = Instant::now().checked_add(info.delay) {
                    let _ = proxy.send_event(super::delegate::Event::Repaint(t));
                }
            });
        let viewport = chrome
            .layout
            .viewport(size, window.scale_factor() as f32, false);
        let content = Rc::new(context.offscreen_context(viewport.size));
        let pending = Rc::new(RefCell::new(vec![]));
        let mut tabs = Tabs::new(waker.proxy.clone())?;
        let home = url.as_str() == "wisp:home";
        let url = if home {
            Url::parse("about:blank")?
        } else {
            url
        };
        chrome
            .home
            .load(&chrome.gui.egui_ctx, &tabs.db, chrome.layout.color_icons)?;
        chrome.engine = tabs.db.option("engine").unwrap_or(0).min(2) as usize;
        chrome.bookmarks = tabs.db.list(false)?;
        let delegate = Rc::new(Delegate {
            redraw_pending: false.into(),
            #[cfg(test)]
            redraw_counts: Default::default(),
            #[cfg(test)]
            unbatched: std::env::var_os("WISP_TEST_UNBATCHED").is_some(),
            drm: tabs.drm.clone(),
            filter: tabs.filter.clone(),
            main_dirty: true.into(),
            side_dirty: false.into(),
            primary: Rc::downgrade(&content),
            secondary: Default::default(),
            pending: Rc::downgrade(&pending),
            active: Default::default(),
            ime: Default::default(),

            window: Rc::downgrade(&window),
            waker: waker.clone(),
        });
        // Servo counts cache entries, not bytes. Allow tuning for image-heavy
        // sessions without silently persisting browsing data across launches.
        let prefs = libservo::Preferences::default();
        // Servo de9da00 lacks complete incremental GC pre-barriers. Only
        // tune heap growth; leave barriers, compaction and heap limits alone.
        let prefs = if std::env::var("WISP_GC_GROWTH").as_deref() == Ok("balanced") {
            libservo::Preferences {
                js_mem_gc_low_frequency_heap_growth: 135,
                js_mem_gc_high_frequency_heap_growth_min: 135,
                js_mem_gc_high_frequency_heap_growth_max: 200,
                ..prefs
            }
        } else {
            prefs
        };
        #[cfg(test)]
        let prefs = if std::env::var("WISP_TEST_9G").as_deref() == Ok("chunks") {
            libservo::Preferences {
                js_mem_gc_empty_chunk_count_min: 0,
                ..prefs
            }
        } else {
            prefs
        };
        #[cfg(test)]
        let fallback = std::env::var_os("WISP_TEST_FALLBACK").is_some();
        #[cfg(not(test))]
        let fallback = false;
        let prefs = libservo::Preferences {
            // Keep font loading, shaping and intrinsic Grid/Flex measurements
            // in Servo, including fonts registered after the initial layout.
            user_agent: std::env::var("WISP_USER_AGENT")
                .ok()
                .filter(|s| {
                    !s.trim().is_empty()
                        && s.len() <= 512
                        && s.bytes().all(|b| (32..127).contains(&b))
                })
                .unwrap_or_else(|| prefs.user_agent.clone()),
            dom_fontface_enabled: true,
            // Servo also gates the secure-context CacheStorage API on this pref.
            dom_serviceworker_enabled: true,
            // Prefer Servo's geometry and observer lifecycle in every realm.
            // Keep the previous script implementation for comparison tests.
            dom_intersection_observer_enabled: !fallback,
            layout_css_font_variations_enabled: true,
            layout_css_aspect_ratio_enabled: true,
            layout_css_container_queries_enabled: true,
            network_http_cache_size: std::env::var("WISP_HTTP_CACHE_ENTRIES")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| (128..=16384).contains(n))
                .unwrap_or(prefs.network_http_cache_size),
            network_http_disk_cache_enabled: std::env::var("WISP_SESSION_DISK_CACHE").as_deref()
                == Ok("1"),
            ..prefs
        };
        let mut opts = libservo::Opts::default();
        let mut profile_lock = None;
        #[cfg(test)]
        let profile = std::env::var_os("WISP_TEST_PROFILE_7B").map(std::path::PathBuf::from);
        #[cfg(not(test))]
        let profile = if cfg!(windows) {
            Some(
                dirs::data_local_dir()
                    .ok_or("Missing local profile directory")?
                    .join("Wisp")
                    .join("Servo"),
            )
        } else {
            None
        };
        if let Some(dir) = profile {
            std::fs::create_dir_all(&dir)?;
            let lock = std::fs::File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(dir.join("profile.lock"))?;
            lock.try_lock()
                .map_err(|_| "Wisp 的網站資料夾已被其他執行個體使用")?;
            profile_lock = Some(lock);
            opts.storage_directory = Some(dir);
        }
        let builder = ServoBuilder::default().opts(opts).preferences(prefs);
        let servo = builder.event_loop_waker(Box::new(waker)).build();
        servo.set_delegate(delegate.clone());
        let site_content = Rc::new(libservo::UserContentManager::new(&servo));
        site_content.add_script(Rc::new(include_str!("cache_read.js").into()));
        #[cfg(test)]
        if std::env::var_os("WISP_TEST_DAILY").is_some() {
            site_content.add_script(Rc::new(include_str!("../../tests/daily_start.js").into()));
        }
        #[cfg(test)]
        if std::env::var_os("WISP_TEST_SITE").is_some() {
            site_content.add_script(Rc::new(include_str!("../../tests/site_probe.js").into()));
        }
        #[cfg(test)]
        let skip = if std::env::var_os("WISP_TEST_BASELINE").is_some() {
            "all".to_owned()
        } else {
            std::env::var("WISP_TEST_SKIP_SCRIPT").unwrap_or_default()
        };
        #[cfg(test)]
        let enabled = |name: &str| skip != "all" && skip != name;
        #[cfg(not(test))]
        let enabled = |_: &str| true;
        #[cfg(test)]
        println!(
            "Scripts native_io={} visibility={} svg={} containers={} animations={}",
            !fallback,
            enabled("visibility"),
            enabled("svg"),
            enabled("containers"),
            enabled("animations")
        );
        if let Some(path) = std::env::var_os("WISP_USER_SCRIPT").map(std::path::PathBuf::from)
            && path.is_absolute()
            && path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 1_048_576)
            && let Ok(script) = std::fs::read_to_string(path)
        {
            site_content.add_script(Rc::new(script.into()));
        }
        if enabled("visibility") {
            site_content.add_script(Rc::new(include_str!("visibility.js").into()));
        }
        #[cfg(test)]
        if fallback {
            site_content.add_script(Rc::new(
                include_str!("../../tests/observer_fallback.js").into(),
            ));
        }
        if enabled("svg") || enabled("containers") || enabled("responsive") {
            let mut script = String::from("(() => {\n");
            script.push_str(include_str!("document_changes.js"));
            if enabled("responsive") {
                script.push_str(include_str!("responsive.js"));
            }
            if enabled("svg") {
                script.push_str(include_str!("svg_color.js"));
            }
            if enabled("containers") {
                script.push_str(include_str!("media_containers.js"));
            }
            script.push_str("\n})();");
            site_content.add_script(Rc::new(script.into()));
        }
        if enabled("animations") {
            // Keep the polyfill's timeline dormant until a page accesses
            // animate(). The installer stays local to this document.
            site_content.add_script(Rc::new(
                concat!(
                    "(() => {\n",
                    include_str!("animations.js"),
                    "\nfunction installWispAnimations() {\n",
                    include_str!("../../vendor/web-animations-js/web-animations.min.js"),
                    "\n}\n})();"
                )
                .into(),
            ));
        }
        let native = tabs.drm.get() && super::router::eligible(&url);
        let view = WebViewBuilder::new(&servo, content.clone())
            .user_content_manager(site_content.clone())
            .url(if native {
                Url::parse("about:blank")?
            } else {
                url.clone()
            })
            .hidpi_scale_factor(Scale::new(window.scale_factor() as f32))
            .delegate(delegate.clone())
            .build();
        tabs.active = tabs.insert(view.clone(), url.clone());
        if native {
            tabs.items[0].enter_native(url);
        }
        tabs.items[0].home = home;
        delegate.active.set(Some(view.id()));
        view.set_focused(!native && window.has_focus());
        servo.spin_event_loop();
        window.request_redraw();
        Ok(Self {
            native: None,
            mount_token: 0,
            #[cfg(test)]
            gpu_probe: None,
            #[cfg(test)]
            direct_copy: std::env::var("WISP_TEST_9E").as_deref() == Ok("direct"),
            secondary: None,
            capture_side: false,
            skip_release: false,
            chrome,
            delegate,
            page_ime: false,
            tabs,
            pending,
            exiting: false,
            viewport,
            content,
            repaint: None,
            animation_due: None,
            occluded: false,
            suspended: false,
            capture: None,
            shortcuts: HashSet::new(),
            view,
            site_content,
            #[cfg(test)]
            page_paints: 0,
            #[cfg(test)]
            wake_pumps: 0,
            #[cfg(test)]
            animation_fallbacks: 0,
            #[cfg(test)]
            ui_redraws: 0,
            #[cfg(test)]
            pump_stats: Default::default(),
            #[cfg(test)]
            draw_stats: Default::default(),
            servo,
            _profile_lock: profile_lock,
            context,
            window,
            cursor: DevicePoint::new(-1., -1.),
            drawable: size.width > 0 && size.height > 0,
            modifiers: ModifiersState::empty(),
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn pump(&self) {
        #[cfg(test)]
        let start = Instant::now();
        self.servo.spin_event_loop();
        #[cfg(test)]
        LoopStats::record(&self.pump_stats, start);
    }

    fn page_input_ready(&self) -> bool {
        !self.tabs.current().native()
            && self.window.has_focus()
            && !self.chrome.editing
            && !self.chrome.modal()
            && !self.tabs.current().home
            && !self.chrome.gui.egui_ctx.egui_wants_keyboard_input()
    }

    fn focused_ime(&self) -> Option<libservo::DeviceIntRect> {
        let (owner, _, rect) = self.delegate.ime.get()?;
        let target = self
            .secondary
            .as_ref()
            .filter(|s| s.focused)
            .map_or_else(|| self.view.id(), |s| s.view.id());
        (owner == target && self.page_input_ready()).then_some(rect)
    }

    fn sync_focus(&self, focused: bool) {
        let enabled = !self.tabs.current().native()
            && focused
            && !self.chrome.modal()
            && !self.chrome.editing
            && !self.tabs.current().home;
        let right = self.secondary.as_ref().is_some_and(|s| s.focused);
        self.view.set_focused(enabled && !right);
        if let Some(side) = &self.secondary {
            side.view.set_focused(enabled && right);
        }
    }
    pub fn focus(&mut self, focused: bool) {
        if !focused {
            if self.chrome.managing_passwords() {
                self.chrome.blur();
                self.window.request_redraw();
            }
            self.modifiers = ModifiersState::empty();
        }
        self.sync_focus(focused);
        self.pump();
    }

    pub fn schedule(&mut self, when: Instant) {
        self.repaint = Some(self.repaint.map_or(when, |old| old.min(when)));
    }

    fn sync_servo_visibility(&self) {
        // The Servo return document under a native DRM controller stays hidden.
        if !self.tabs.current().native() {
            if self.suspended {
                self.view.hide();
            } else {
                self.view.show();
            }
        }
        if let Some(side) = &self.secondary {
            if self.suspended {
                side.view.hide();
            } else {
                side.view.show();
            }
        }
    }

    fn update_visibility(&mut self) {
        // Windows may retain a nonzero client size when minimized. Loss of
        // focus alone is not sufficient: both windows may still be on screen.
        let suspended = !self.drawable || self.occluded || self.window.is_minimized() == Some(true);
        if self.suspended == suspended {
            return;
        }
        self.suspended = suspended;
        self.animation_due = None;
        self.sync_servo_visibility();
        if self.native.is_some() {
            self.sync_native();
        }
        if !suspended {
            self.delegate.main_dirty.set(true);
            self.delegate.side_dirty.set(true);
            self.window.request_redraw();
        }
    }

    pub fn wait(&mut self) -> ControlFlow {
        #[cfg(windows)]
        let copy_due = crate::browser::credentials::CopyLease::poll(&mut self.chrome.password_copy);
        #[cfg(not(windows))]
        let copy_due: Option<Instant> = None;
        self.update_visibility();
        if self.suspended {
            self.animation_due = None;
            return copy_due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil);
        }
        let now = Instant::now();
        let mut redraw = self.repaint.is_some_and(|t| t <= now);
        if redraw {
            #[cfg(test)]
            {
                self.ui_redraws += 1;
            }
            self.repaint = None;
        }
        // Servo's refresh driver normally wakes us on its own. Only step in
        // after a visible animation has missed several normal frame intervals.
        // Do not slide this deadline forward on unrelated input/wake events.
        let active =
            (!self.tabs.current().native() && !self.tabs.current().home && self.view.animating())
                || self.secondary.as_ref().is_some_and(|s| s.view.animating());
        if active {
            const GAP: std::time::Duration = std::time::Duration::from_millis(50);
            if *self.animation_due.get_or_insert(now + GAP) <= now {
                #[cfg(test)]
                {
                    self.animation_fallbacks += 1;
                }
                self.animation_due = Some(now + GAP);
                if self.view.animating() {
                    self.delegate.main_dirty.set(true);
                }
                if self.secondary.as_ref().is_some_and(|s| s.view.animating()) {
                    self.delegate.side_dirty.set(true);
                }
                self.pump();
                redraw = true;
            }
        } else {
            self.animation_due = None;
        }
        if redraw {
            self.window.request_redraw();
        }
        self.repaint
            .into_iter()
            .chain(self.animation_due)
            .chain(copy_due)
            .min()
            .map_or(ControlFlow::Wait, ControlFlow::WaitUntil)
    }

    fn sync_viewport(&mut self) {
        let scale = self.window.scale_factor() as f32;
        #[cfg(test)]
        let scale = self.chrome.test_dpi.unwrap_or(scale);
        let next = self
            .chrome
            .layout
            .viewport(self.context.size(), scale, self.chrome.immersive);
        let next = if let Some(side) = &mut self.secondary {
            let layout = PaneLayout::new(next, scale, side.ratio, side.layout.peek);
            if layout.right.size != side.layout.right.size {
                self.delegate.side_dirty.set(true);
                side.view.resize(layout.right.size);
            }
            side.layout = layout;
            layout.left
        } else {
            next
        };
        if next.size != self.viewport.size {
            self.delegate.main_dirty.set(true);
            self.view.resize(next.size);
            self.pump();
        }
        self.viewport = next;
    }

    fn end_pane(&mut self) {
        if let Some(side) = self.secondary.take() {
            self.delegate.secondary.set(None);
            if self
                .delegate
                .ime
                .get()
                .is_some_and(|(owner, _, _)| owner == side.view.id())
            {
                self.delegate.ime.set(None);
            }
            if self.capture == Some(true) {
                self.capture = Some(false);
            }
            self.capture_side = false;
            self.sync_viewport();
        }
    }
    fn pane(&mut self, url: Url, peek: bool) {
        self.end_pane();
        if self.tabs.current().home {
            return;
        }
        self.chrome.blur();
        let scale = self.window.scale_factor() as f32;
        let layout = PaneLayout::new(self.viewport, scale, 0.5, peek);
        // Both content buffers have the same surfman parent. No second GL context or native window.
        let content = Rc::new(self.context.offscreen_context(layout.right.size));
        let view = WebViewBuilder::new(&self.servo, content.clone())
            .user_content_manager(self.site_content.clone())
            .url(url)
            .delegate(self.delegate.clone())
            .hidpi_scale_factor(Scale::new(scale))
            .build();
        if self.suspended {
            view.hide();
        } else {
            view.show();
        }
        self.delegate.secondary.set(Some(view.id()));
        self.delegate.side_dirty.set(true);
        self.secondary = Some(Secondary {
            view,
            content,
            layout,
            ratio: 0.5,
            focused: peek,
        });
        self.sync_viewport();
    }
    fn space(&mut self, n: usize) {
        if let Some(id) = self.tabs.destination(n) {
            self.activate(id);
        } else {
            self.tabs.space = n;
            self.open_tab(Url::parse("about:blank").unwrap(), true);
        }
    }
    fn route(&mut self, url: Url) {
        self.native = None;
        self.chrome.blur();
        if self.tabs.drm.get() && super::router::eligible(&url) {
            self.end_pane();
            self.delegate.ime.set(None);
            let i = self.tabs.index(self.tabs.active);
            self.tabs.items[i].enter_native(url);
            self.sync_native();
        } else {
            self.tabs.navigate(url);
            if self.suspended {
                self.view.hide();
            }
            self.delegate.main_dirty.set(true);
            self.sync_focus(self.window.has_focus());
        }
        self.window.request_redraw();
    }

    fn sync_native(&mut self) {
        if !self.tabs.current().native() {
            self.native = None;
            return;
        }
        if !self.tabs.drm.get() {
            self.route(self.tabs.current().url.clone());
            return;
        }
        if self.native.is_none() {
            self.mount_token = self.mount_token.wrapping_add(1);
            let url = self.tabs.current().url.clone();
            match super::drm_host::DrmHost::mount(
                &self.window,
                &url,
                self.viewport,
                self.mount_token,
                self.delegate.waker.proxy.clone(),
            ) {
                Ok(host) => self.native = Some(host),
                Err(error) => {
                    eprintln!("Native DRM unavailable, disabling for this session: {error}");
                    self.tabs.drm.set(false);
                    self.route(url);
                    return;
                }
            }
        }
        if let Some(host) = &mut self.native {
            host.sync(
                self.viewport,
                !self.suspended
                    && !self.chrome.modal()
                    && !self.chrome.editing
                    && !self.chrome.expanded,
            );
        }
    }

    pub fn tab_event(&mut self, event: Event) -> bool {
        match event {
            Event::Route(id, url) if id == self.view.id() && !self.tabs.current().native() => {
                self.route(url);
            }
            Event::Native(token, url)
                if self.native.as_ref().is_some_and(|host| host.token == token) =>
            {
                if super::router::eligible(&url) && self.tabs.drm.get() {
                    let i = self.tabs.index(self.tabs.active);
                    self.tabs.items[i].enter_native(url);
                } else {
                    self.route(url);
                }
            }
            Event::Context(id, link, image)
                if id == self.view.id()
                    && !self.tabs.current().native()
                    && !self.chrome.modal()
                    && self.secondary.as_ref().is_none_or(|s| !s.layout.peek) =>
            {
                let scale = self.window.scale_factor() as f32;
                let at = egui::pos2(self.cursor.x / scale, self.cursor.y / scale);
                self.action(Action::WebMenu(at, link, image));
            }
            Event::Peek(id, url) => {
                if self.view.id() == id && !self.tabs.current().native() && !self.chrome.modal() {
                    self.action(Action::Pane(url, true));
                }
            }
            Event::Closed(id) if self.delegate.secondary.get() == Some(id) => {
                self.action(Action::EndPane);
            }
            Event::Icon(id) => {
                if let Some(i) = self.tabs.find(id) {
                    if self.tabs.items[i].native() {
                        return false;
                    }
                    let tab = &mut self.tabs.items[i];
                    let view = tab.live().unwrap();
                    if let Some(url) = view.url()
                        && let Some(bytes) = crate::ui::favicon::pixels(view)
                    {
                        let icon = self.chrome.home.icons.upload(
                            &self.chrome.gui.egui_ctx,
                            &url,
                            bytes.into(),
                            self.chrome.layout.color_icons,
                        );
                        self.chrome.home.update(&self.tabs.db, &url, &icon);
                        tab.icon = Some(icon);
                    }
                }
            }
            Event::Found(id, seq, label) => {
                if (id == self.view.id() || self.delegate.secondary.get() == Some(id))
                    && seq == self.chrome.find.sequence
                {
                    self.chrome.find.result = label;
                }
            }
            Event::Created => {
                let queue = self.pending.take();
                for child in queue {
                    let url = child
                        .url()
                        .unwrap_or_else(|| Url::parse("about:blank").unwrap());
                    let id = self.tabs.insert(child, url);
                    self.activate(id);
                }
            }
            Event::Closed(v) => {
                if let Some(i) = self.tabs.find(v)
                    && !self.tabs.items[i].native()
                {
                    return self.action(Action::CloseTab(self.tabs.items[i].id));
                }
            }
            Event::Changed(id, complete) => self.tabs.changed(id, complete),
            Event::Playing(id) => {
                // A tab may have returned to the foreground since the callback.
                if let Some(i) = self.tabs.find(id)
                    && self.tabs.items[i].id != self.tabs.active
                    && let Some(view) = self.tabs.items[i].live()
                {
                    crate::browser::media_policy::background(view);
                }
                return false;
            }
            Event::Idle(id, g) => {
                self.tabs.idle(id, g);
                return false;
            }
            Event::Snapshot(id, g, url, pos) => self.tabs.snapshot(id, g, url, pos),
            _ => return false,
        }
        self.window.request_redraw();
        false
    }
    fn activate(&mut self, id: u64) {
        if id != self.tabs.active {
            self.native = None;
        }
        self.end_pane();
        self.chrome.blur();
        self.capture = None;
        self.delegate.ime.set(None);
        self.view = self.tabs.select(id, |url| {
            WebViewBuilder::new(&self.servo, self.content.clone())
                .user_content_manager(self.site_content.clone())
                .url(url)
                .delegate(self.delegate.clone())
                .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
                .build()
        });
        self.delegate.active.set(Some(self.view.id()));
        if self.suspended {
            self.view.hide();
        }
        self.delegate.main_dirty.set(true);
        self.view
            .set_hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32));
        self.sync_native();
        self.sync_focus(self.window.has_focus());

        self.window.set_title(
            &self
                .view
                .page_title()
                .map_or_else(|| "Wisp".into(), |t| format!("{t} — Wisp")),
        );
    }
    fn open_tab(&mut self, url: Url, home: bool) -> u64 {
        let native = self.tabs.drm.get() && super::router::eligible(&url);
        let v = WebViewBuilder::new(&self.servo, self.content.clone())
            .user_content_manager(self.site_content.clone())
            .url(if native {
                Url::parse("about:blank").unwrap()
            } else {
                url.clone()
            })
            .delegate(self.delegate.clone())
            .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
            .build();
        let id = self.tabs.insert(v, url.clone());
        if native {
            self.tabs.items.last_mut().unwrap().enter_native(url);
        }
        self.activate(id);
        self.tabs.items.last_mut().unwrap().home = home;
        self.chrome.home.focus = home;
        id
    }
    fn action(&mut self, action: Action) -> bool {
        // A web-initiated close can invalidate a queued menu command.
        if let Action::Select(id)
        | Action::CloseTab(id)
        | Action::Pin(id)
        | Action::CopyUrl(id)
        | Action::Duplicate(id)
        | Action::MoveSpace(id, _)
        | Action::TabMenu(id, _)
        | Action::NameFolder(id, ..) = &action
            && !self.tabs.items.iter().any(|t| t.id == *id)
        {
            return false;
        }
        let closing = matches!(action, Action::Close)
            || (matches!(action, Action::CloseTab(_)) && self.tabs.items.len() == 1);
        if closing && self.tabs.downloads.active_count() > 0 {
            self.chrome.act(Action::ConfirmExit, &self.view);
            self.sync_native();
            self.sync_focus(self.window.has_focus());
            self.window.request_redraw();
            return false;
        }
        if self.chrome.modal() && !matches!(action, Action::Match(_)) {
            self.chrome.blur();
        }
        match action {
            Action::OpenUrl(url) => {
                self.open_tab(url, false);
            }
            Action::Download(url) => {
                self.tabs.download(url);
                self.chrome.act(Action::Downloads, &self.view);
            }
            Action::CopyLink(url) => self
                .chrome
                .gui
                .egui_winit
                .set_clipboard_text(url.to_string()),
            Action::Pane(url, _)
                if self.tabs.current().native()
                    || (self.tabs.drm.get() && super::router::eligible(&url)) =>
            {
                self.open_tab(url, false);
            }
            Action::Pane(url, peek) => self.pane(url, peek),
            Action::Ratio(r) => {
                if let Some(side) = &mut self.secondary {
                    side.ratio = r;
                }
            }
            Action::EndPane => self.end_pane(),
            Action::Promote => {
                let url = self.secondary.as_ref().and_then(|s| s.view.url());
                self.end_pane();
                if let Some(url) = url {
                    self.open_tab(url, false);
                }
            }
            Action::Space(n) => self.space(n),
            Action::MoveSpace(id, n) => {
                let i = self.tabs.index(id);
                self.tabs.items[i].space = n;
                self.tabs.last[n] = id;
                if self.tabs.active == id {
                    self.space(self.tabs.space);
                }
            }
            Action::Find if self.tabs.current().home => {
                self.chrome.act(Action::Search, &self.view);
            }
            Action::Focus | Action::Search => {
                self.chrome.history = self.tabs.db.list(true).unwrap_or_default();
                self.chrome.act(action, &self.view);
            }
            Action::Match(step) => {
                let f = &mut self.chrome.find;
                f.index = if step == 0 {
                    0
                } else {
                    f.index.wrapping_add(step)
                };
                f.sequence += 1;
                let seq = f.sequence;
                let view = self
                    .secondary
                    .as_ref()
                    .filter(|s| s.focused)
                    .map_or(&self.view, |s| &s.view);
                let id = view.id();
                let proxy = self.delegate.waker.proxy.clone();
                let units = f.query.encode_utf16().take(512).collect::<Vec<_>>();
                let script = format!("{}({units:?},{})", include_str!("find.js"), f.index);
                view.evaluate_javascript(script, move |result| {
                    let label = match result {
                        Ok(libservo::JSValue::String(s)) => s,
                        _ => "搜尋失敗".into(),
                    };
                    let _ = proxy.send_event(Event::Found(id, seq, label));
                });
            }
            Action::Zoom(delta) => {
                let view = self
                    .secondary
                    .as_ref()
                    .filter(|s| s.focused)
                    .map_or(&self.view, |s| &s.view);
                let zoom = if delta == 0 {
                    1.
                } else {
                    (view.page_zoom() + 0.1 * delta as f32).clamp(0.3, 3.)
                };
                view.set_page_zoom(zoom);
                self.delegate.main_dirty.set(true);
                self.delegate.side_dirty.set(true);
            }
            Action::Fullscreen => self.window.set_fullscreen(
                self.window
                    .fullscreen()
                    .is_none()
                    .then_some(winit::window::Fullscreen::Borderless(None)),
            ),
            Action::Drm => {
                let enabled = !self.tabs.drm.get();
                self.tabs.drm.set(enabled);
                self.tabs.db.set_option("drm", u64::from(enabled));
                let url = self.tabs.current().url.clone();
                if super::router::eligible(&url) {
                    self.route(url);
                }
            }
            Action::Back | Action::Forward | Action::Reload if self.native.is_some() => {
                self.native.as_ref().unwrap().history(match action {
                    Action::Back => -1,
                    Action::Forward => 1,
                    _ => 0,
                });
            }
            Action::Filter(site) => {
                if site {
                    self.tabs.filter.toggle_site(&self.tabs.current().url);
                } else {
                    let enabled = !self.tabs.filter.enabled.get();
                    self.tabs.filter.enabled.set(enabled);
                    self.tabs.db.set_option("block", u64::from(enabled));
                }
                self.chrome.act(Action::Center, &self.view);
            }
            Action::Engine(n) => {
                self.chrome.engine = n;
                self.tabs.db.set_option("engine", n as u64);
                self.chrome.act(Action::Center, &self.view);
            }
            Action::SiteData | Action::RemoveData(_) => {
                let manager = self.servo.site_data_manager();
                let types = libservo::StorageType::all();
                if let Action::RemoveData(target) = action {
                    let names = match target {
                        Some(name) => vec![name],
                        None => manager
                            .site_data(types)
                            .iter()
                            .map(|site| site.name())
                            .collect(),
                    };
                    let sites: Vec<_> = names.iter().map(String::as_str).collect();
                    manager.clear_site_data(&sites, types);
                }
                self.chrome.act(Action::SiteData, &self.view);
                self.chrome.site_data.sites = manager.site_data(types);
            }
            Action::Clear(true) => {
                if let Err(e) = self.tabs.db.clear_history() {
                    eprintln!("Clear history: {e}");
                }
                self.chrome.history.clear();
                self.chrome.home.icons.clear();
                self.chrome.act(Action::Center, &self.view);
            }
            Action::Delay(n) => {
                self.tabs.set_delay(n);
                self.chrome.act(Action::Center, &self.view);
            }
            Action::Close | Action::ExitNow => {
                self.native = None;
                return true;
            }
            Action::New => {
                self.open_tab(Url::parse("about:blank").unwrap(), true);
            }
            Action::CopyUrl(id) => {
                let url = &self.tabs.items[self.tabs.index(id)].url;
                self.chrome
                    .gui
                    .egui_winit
                    .set_clipboard_text(url.to_string());
            }
            Action::Duplicate(id) => {
                let t = &self.tabs.items[self.tabs.index(id)];
                self.open_tab(t.url.clone(), t.home);
            }
            Action::Undo => {
                if let Some(saved) = self.tabs.closed.pop() {
                    self.tabs.space = saved.space;
                    let id = self.open_tab(saved.url, saved.home);
                    let mut t = self.tabs.items.pop().unwrap();
                    t.folder = saved.folder;
                    t.pinned = saved.pinned;
                    self.tabs
                        .items
                        .insert(saved.index.min(self.tabs.items.len()), t);
                    self.tabs.items.sort_by_key(|t| !t.pinned);
                    debug_assert_eq!(self.tabs.active, id);
                }
            }
            Action::Fold(name) => {
                if !self.tabs.collapsed[self.tabs.space].remove(&name) {
                    self.tabs.collapsed[self.tabs.space].insert(name);
                }
            }
            Action::Group(id, name, rename) => {
                if self.tabs.items.iter().any(|t| t.id == id) {
                    self.tabs.organize(id, name, rename);
                }
            }
            Action::Reorder(id, to) => {
                if self.tabs.items.iter().any(|t| t.id == id) {
                    self.tabs.reorder(id, to);
                }
            }
            Action::Go(url) => self.route(url),
            Action::Select(id) => self.activate(id),
            Action::Pin(id) => self.tabs.pin(id),
            Action::CloseTab(id) => {
                if id == self.tabs.active {
                    self.native = None;
                }
                if self.tabs.items.len() == 1 {
                    return true;
                }
                let successor = (self.tabs.active == id).then(|| self.tabs.relative(1));
                self.tabs.remove(id);
                if let Some(next) = successor {
                    if id == next {
                        self.open_tab(Url::parse("about:blank").unwrap(), true);
                    } else {
                        self.activate(next);
                    }
                }
            }
            Action::Bookmark => {
                let current = self.tabs.current();
                if let Some(url) = (if current.native() {
                    Some(current.url.clone())
                } else {
                    self.view.url()
                })
                .filter(|u| matches!(u.scheme(), "https" | "http") && u.password().is_none())
                {
                    let remove = self.chrome.bookmarks.iter().any(|(u, _)| u == &url);
                    let title = current.title.clone();
                    match self
                        .tabs
                        .db
                        .bookmark(&url, &title, remove)
                        .and_then(|_| self.tabs.db.list(false))
                    {
                        Ok(list) => self.chrome.bookmarks = list,
                        Err(e) => eprintln!("Bookmarks: {e}"),
                    }
                }
            }
            Action::History => match self.tabs.db.list(true) {
                Ok(list) => {
                    self.chrome.history = list;
                    self.chrome.act(Action::History, &self.view);
                }
                Err(e) => eprintln!("History: {e}"),
            },
            other => self.chrome.act(other, &self.view),
        }
        self.sync_viewport();
        self.sync_focus(self.window.has_focus());
        self.pump();
        self.window.request_redraw();
        false
    }

    fn compose(&mut self) -> bool {
        let editing = self.chrome.editing;
        let prev = self.viewport;
        if self.chrome.home.color != self.chrome.layout.color_icons {
            let color = self.chrome.layout.color_icons;
            self.chrome.home.refresh(&self.chrome.gui.egui_ctx, color);
            for tab in &mut self.tabs.items {
                if let Some(old) = tab.icon.take() {
                    tab.icon = Some(self.chrome.home.icons.upload(
                        &self.chrome.gui.egui_ctx,
                        &tab.url,
                        old.rgba,
                        color,
                    ));
                }
            }
        }
        let pane = self.secondary.as_ref().map(|s| {
            (
                s.layout,
                s.view.url().map_or_else(
                    || "載入中…".into(),
                    |u| {
                        if u.scheme() == "data" {
                            "本機頁面".into()
                        } else {
                            u.to_string()
                        }
                    },
                ),
            )
        });
        let full = self.secondary.as_ref().map_or(prev, |s| s.layout.full);
        let action = self
            .chrome
            .run(&self.window, &self.view, full, &self.tabs, pane);
        if editing != self.chrome.editing {
            self.sync_focus(self.window.has_focus());
            self.pump();
        }
        #[cfg(test)]
        if let Some(probe) = &mut self.gpu_probe {
            probe.mark();
        }
        // Each pane keeps its offscreen FBO until resize. Reuse its pixels on
        // chrome-only redraws, but always blit to the current window backbuffer.
        // Clear before paint so a reentrant frame notification isn't lost.
        if !self.tabs.current().native()
            && !self.tabs.current().home
            && self.delegate.main_dirty.replace(false)
        {
            #[cfg(test)]
            {
                self.page_paints += 1;
            }
            self.view.paint();
        }
        if let Some(side) = &self.secondary
            && self.delegate.side_dirty.replace(false)
        {
            side.view.paint();
        }
        self.sync_native();
        #[cfg(test)]
        if let Some(probe) = &mut self.gpu_probe {
            probe.mark();
        }
        self.context.prepare_for_rendering();
        #[cfg(test)]
        let copied = self.direct_copy
            && !self.tabs.current().native()
            && !self.tabs.current().home
            && gpu_probe::direct(&self.content, prev);
        #[cfg(not(test))]
        let copied = false;
        if !copied
            && !self.tabs.current().native()
            && !self.tabs.current().home
            && let Some(blit) = self.content.render_to_parent_callback()
        {
            // Servo expects GL coordinates measured from the bottom left.
            let bottom = self
                .context
                .size()
                .height
                .saturating_sub(prev.y + prev.size.height);
            blit(
                &self.context.glow_gl_api(),
                euclid::default::Rect::new(
                    euclid::point2(prev.x as i32, bottom as i32),
                    euclid::size2(prev.size.width as i32, prev.size.height as i32),
                ),
            );
        }
        if let Some(side) = &self.secondary
            && let Some(blit) = side.content.render_to_parent_callback()
        {
            let r = side.layout.right;
            let bottom = self
                .context
                .size()
                .height
                .saturating_sub(r.y + r.size.height);
            blit(
                &self.context.glow_gl_api(),
                euclid::default::Rect::new(
                    euclid::point2(r.x as i32, bottom as i32),
                    euclid::size2(r.size.width as i32, r.size.height as i32),
                ),
            );
        }
        #[cfg(test)]
        if let Some(probe) = &mut self.gpu_probe {
            probe.mark();
        }
        self.chrome.gui.paint(&self.window);
        #[cfg(test)]
        if let Some(probe) = &mut self.gpu_probe {
            probe.mark();
        }
        // egui owns the native input method while the address editor is active.
        if self.chrome.editing || self.chrome.gui.egui_ctx.egui_wants_keyboard_input() {
            self.page_ime = false;
        } else if let Some(rect) = self.focused_ime() {
            if !self.page_ime {
                self.window.set_ime_allowed(true);
            }
            self.page_ime = true;
            let prev = self
                .secondary
                .as_ref()
                .filter(|s| s.focused)
                .map_or(prev, |s| s.layout.right);
            self.window.set_ime_cursor_area(
                PhysicalPosition::new(prev.x as i32 + rect.min.x, prev.y as i32 + rect.min.y),
                PhysicalSize::new(rect.width().max(1) as u32, rect.height().max(1) as u32),
            );
        } else if self.page_ime {
            self.window.set_ime_allowed(false);
            self.page_ime = false;
        }
        if self.over_page() && self.capture != Some(false) {
            use libservo::{Cursor, NamedCursor};
            use winit::window::CursorIcon;
            let view = self
                .secondary
                .as_ref()
                .filter(|_| self.to_right())
                .map_or(&self.view, |s| &s.view);
            self.window.set_cursor(match view.cursor() {
                Cursor::Named(NamedCursor::Pointer) => CursorIcon::Pointer,
                Cursor::Named(NamedCursor::Text) => CursorIcon::Text,
                Cursor::Named(NamedCursor::Grab) => CursorIcon::Grab,
                Cursor::Named(NamedCursor::Grabbing) => CursorIcon::Grabbing,
                Cursor::Named(NamedCursor::Crosshair) => CursorIcon::Crosshair,
                _ => CursorIcon::Default,
            });
        }
        self.sync_viewport();
        action.is_some_and(|a| self.action(a))
    }

    fn draw(&mut self) -> bool {
        if self.suspended {
            return false;
        }
        #[cfg(test)]
        let start = Instant::now();
        let close = self.compose();
        self.window.pre_present_notify();
        self.context.present();
        #[cfg(test)]
        LoopStats::record(&self.draw_stats, start);
        self.animation_due = None;
        close
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.drawable = size.width != 0 && size.height != 0;
        self.update_visibility();
        if self.drawable {
            self.context.resize(size);
            self.sync_viewport();
            self.window.request_redraw();
        }
    }

    fn right_hit(&self) -> bool {
        self.secondary
            .as_ref()
            .is_some_and(|s| s.layout.right.contains(self.cursor.x, self.cursor.y))
    }
    fn to_right(&self) -> bool {
        if self.capture == Some(true) {
            self.capture_side
        } else {
            self.right_hit()
        }
    }
    fn over_page(&self) -> bool {
        let scale = self.window.scale_factor() as f32;
        self.drawable
            && !self.tabs.current().native()
            && !self.tabs.current().home
            && (self.right_hit()
                || (!self.secondary.as_ref().is_some_and(|s| s.layout.peek)
                    && self.viewport.contains(self.cursor.x, self.cursor.y)))
            && !self.chrome.intercepts(
                self.cursor.x / scale,
                self.cursor.y / scale,
                self.context.size().width as f32 / scale,
            )
    }
    fn point(&self) -> DevicePoint {
        let area = self
            .secondary
            .as_ref()
            .filter(|_| self.to_right())
            .map_or(self.viewport, |s| s.layout.right);
        DevicePoint::new(self.cursor.x - area.x as f32, self.cursor.y - area.y as f32)
    }

    fn cursor_moved(&mut self, p: PhysicalPosition<f64>) {
        let was_over = self.over_page();
        self.cursor = DevicePoint::new(p.x as f32, p.y as f32);
        let scale = self.window.scale_factor() as f32;
        if self.capture.is_none()
            && self.chrome.pointer(
                self.cursor.x / scale,
                self.cursor.y / scale,
                self.context.size().width as f32 / scale,
            )
        {
            self.window.request_redraw();
        }
        if self.capture.unwrap_or_else(|| self.over_page()) {
            self.input(InputEvent::MouseMove(MouseMoveEvent::new(
                self.point().into(),
            )));
        } else if was_over {
            self.leave_page();
        }
    }
    fn leave_page(&self) {
        self.input(InputEvent::MouseLeftViewport(
            MouseLeftViewportEvent::default(),
        ));
    }
    fn input(&self, event: InputEvent) {
        // Forward every sample in order. A burst of pointer events only needs
        // one pending turn to drain Servo's response queues.
        let batch = matches!(&event, InputEvent::MouseMove(_) | InputEvent::Wheel(_));
        let keyboard = matches!(&event, InputEvent::Keyboard(_) | InputEvent::Ime(_));
        if let Some(side) = &self.secondary
            && if keyboard {
                side.focused
            } else {
                self.to_right()
            }
        {
            side.view.notify_input_event(event);
        } else {
            self.view.notify_input_event(event);
        }
        if batch {
            libservo::EventLoopWaker::wake(&self.delegate.waker);
        } else {
            self.pump();
        }
    }
    fn scroll(&self, delta: MouseScrollDelta) {
        if self.over_page() {
            self.input(InputEvent::Wheel(WheelEvent::new(
                wheel_pixels(delta),
                self.point().into(),
                self.keys(),
            )));
        }
    }

    fn keys(&self) -> Modifiers {
        let mut keys = Modifiers::empty();
        keys.set(Modifiers::CONTROL, self.modifiers.control_key());
        keys.set(Modifiers::SHIFT, self.modifiers.shift_key());
        keys.set(Modifiers::ALT, self.modifiers.alt_key());
        keys.set(Modifiers::META, self.modifiers.super_key());
        keys
    }

    fn mouse(&mut self, button: MouseButton, state: ElementState) -> bool {
        let down = state.is_pressed();
        if self.skip_release && button == MouseButton::Left && !down {
            self.skip_release = false;
            return true;
        }
        let page = self.capture.unwrap_or_else(|| self.over_page());
        if page
            && down
            && button == MouseButton::Left
            && self.modifiers.shift_key()
            && !self.right_hit()
        {
            let point = self.point();
            let scale = self.view.device_pixels_per_css_pixel().get();
            let proxy = self.delegate.waker.proxy.clone();
            let id = self.view.id();
            let script = format!(
                "document.elementFromPoint({},{})?.closest('a[href]')?.href",
                point.x / scale,
                point.y / scale
            );
            self.view.evaluate_javascript(script, move |res| {
                if let Ok(libservo::JSValue::String(href)) = res
                    && let Ok(url) = Url::parse(&href)
                    && matches!(url.scheme(), "http" | "https")
                {
                    let _ = proxy.send_event(Event::Peek(id, url));
                }
            });
            self.skip_release = true;
            return true;
        }
        if down {
            self.capture_side = self.right_hit();
            self.capture = Some(page);
            if page {
                self.chrome.blur();
                if let Some(side) = &mut self.secondary {
                    side.focused = self.capture_side;
                }
                self.sync_focus(true);
                self.window.request_redraw();
            }
        }
        if page {
            let b = match button {
                MouseButton::Left => ServoButton::Primary,
                MouseButton::Right => ServoButton::Secondary,
                MouseButton::Middle => ServoButton::Auxiliary,
                MouseButton::Back => ServoButton::Back,
                MouseButton::Forward => ServoButton::Forward,
                MouseButton::Other(n) => ServoButton::Other(n),
            };
            let a = if down {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            };
            self.input(InputEvent::MouseButton(MouseButtonEvent::new(
                a,
                b,
                self.point().into(),
            )));
        }
        if !down {
            self.capture = None;
        }
        page
    }

    fn key(&mut self, event: &KeyEvent) -> bool {
        let ctrl = self.modifiers.control_key()
            || (cfg!(target_os = "macos") && self.modifiers.super_key());
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        use KeyCode::*;
        if let PhysicalKey::Code(code) = event.physical_key {
            let shortcut = match code {
                KeyS if ctrl && shift => Some(Action::Spaces),
                Digit1 if ctrl && alt => Some(Action::Space(0)),
                Digit2 if ctrl && alt => Some(Action::Space(1)),
                Digit3 if ctrl && alt => Some(Action::Space(2)),
                KeyT if ctrl && shift => Some(Action::Undo),
                KeyT if ctrl => Some(Action::New),
                KeyW if ctrl => Some(Action::CloseTab(self.tabs.active)),
                KeyH if ctrl => Some(Action::History),
                KeyJ if ctrl => Some(Action::Downloads),
                Tab if ctrl => Some(Action::Select(self.tabs.relative(if shift {
                    -1
                } else {
                    1
                }))),
                KeyF if ctrl && shift => Some(Action::Immersive),
                KeyF if ctrl => Some(Action::Find),
                Equal | NumpadAdd if ctrl => Some(Action::Zoom(1)),
                Minus | NumpadSubtract if ctrl => Some(Action::Zoom(-1)),
                Digit0 | Numpad0 if ctrl => Some(Action::Zoom(0)),
                Comma if ctrl => Some(Action::Center),
                F11 => Some(Action::Fullscreen),
                KeyK if ctrl => Some(Action::Search),
                Escape if self.chrome.modal() => Some(Action::Dismiss),
                Escape if self.secondary.is_some() => Some(Action::EndPane),
                Escape if self.chrome.immersive && !self.chrome.editing => Some(Action::Immersive),
                KeyL if ctrl && shift => Some(Action::Switch),
                KeyB if ctrl && shift => Some(Action::Collapse),
                KeyL if ctrl => Some(Action::Focus),
                KeyR if ctrl => Some(Action::Reload),
                KeyD if ctrl => Some(Action::Bookmark),
                F5 => Some(Action::Reload),
                ArrowLeft if alt => Some(Action::Back),
                ArrowRight if alt => Some(Action::Forward),
                _ => None,
            };
            if !event.state.is_pressed() && self.shortcuts.remove(&code) {
                return true;
            }
            if let Some(action) = shortcut {
                if event.state.is_pressed() && !event.repeat {
                    self.shortcuts.insert(code);
                    self.exiting = self.action(action);
                }
                return true;
            }
        }
        if !self.page_input_ready() {
            return false;
        }
        let key = match &event.logical_key {
            Key::Character(s) => libservo::Key::Character(s.to_string()),
            Key::Named(n) => libservo::Key::Named(
                format!("{n:?}")
                    .parse()
                    .unwrap_or(libservo::NamedKey::Unidentified),
            ),
            _ => libservo::Key::Named(libservo::NamedKey::Unidentified),
        };
        let code = match event.physical_key {
            PhysicalKey::Code(c) => format!("{c:?}")
                .parse()
                .unwrap_or(libservo::Code::Unidentified),
            _ => libservo::Code::Unidentified,
        };
        let location = match event.location {
            KeyLocation::Standard => Location::Standard,
            KeyLocation::Numpad => Location::Numpad,
            KeyLocation::Left => Location::Left,
            KeyLocation::Right => Location::Right,
        };
        let state = if event.state.is_pressed() {
            KeyState::Down
        } else {
            KeyState::Up
        };
        self.input(InputEvent::Keyboard(KeyboardEvent::new_without_event(
            state,
            key,
            code,
            location,
            self.keys(),
            event.repeat,
            false,
        )));
        true
    }

    fn edge(&self) -> Option<ResizeDirection> {
        use ResizeDirection::*;
        if self.window.is_maximized() {
            return None;
        }
        let size = self.context.size();
        let x = self.cursor.x;
        let y = self.cursor.y;
        let edge = 4. * self.window.scale_factor() as f32;
        match (
            x < edge,
            y < edge,
            x >= size.width as f32 - edge,
            y >= size.height as f32 - edge,
        ) {
            (true, true, _, _) => Some(NorthWest),
            (_, true, true, _) => Some(NorthEast),
            (true, _, _, true) => Some(SouthWest),
            (_, _, true, true) => Some(SouthEast),
            (true, _, _, _) => Some(West),
            (_, true, _, _) => Some(North),
            (_, _, true, _) => Some(East),
            (_, _, _, true) => Some(South),
            _ => None,
        }
    }

    pub fn handle(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::CloseRequested => return self.action(Action::Close),
            WindowEvent::Destroyed => {
                self.native = None;
                return true;
            }
            WindowEvent::RedrawRequested => {
                // Clear before paint so notifications during composition
                // can schedule the next frame, including after a resize.
                self.delegate.redraw_pending.set(false);
                return self.draw();
            }
            WindowEvent::Occluded(hidden) => {
                self.occluded = *hidden;
                self.update_visibility();
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.capture = None;
                    self.shortcuts.clear();
                    self.skip_release = false;
                }
                self.focus(*focused);
            }
            WindowEvent::Resized(size) => self.resize(*size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.delegate.main_dirty.set(true);
                self.delegate.side_dirty.set(true);
                if let Some(side) = &self.secondary {
                    side.view
                        .set_hidpi_scale_factor(Scale::new(*scale_factor as f32));
                }
                self.view
                    .set_hidpi_scale_factor(Scale::new(*scale_factor as f32));
                self.sync_viewport();
                self.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::MouseWheel { delta, .. } if self.over_page() => {
                if self.modifiers.control_key() {
                    self.action(Action::Zoom(wheel_pixels(*delta).y.signum() as i8));
                } else {
                    self.scroll(*delta);
                }
                return false;
            }
            WindowEvent::CursorMoved {
                position,
                device_id,
            } => {
                let was = self.over_page();
                self.cursor_moved(*position);
                if self.capture.unwrap_or_else(|| self.over_page()) {
                    if !was {
                        self.chrome.event(
                            &self.window,
                            &WindowEvent::CursorLeft {
                                device_id: *device_id,
                            },
                        );
                    }
                    return false;
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.over_page() {
                    self.leave_page();
                }
                self.cursor = DevicePoint::new(-1., -1.);
                if self.capture.is_none()
                    && (self.chrome.immersive
                        || self.chrome.layout.sidebar == crate::ui::layout::Sidebar::Auto)
                    && !self.chrome.editing
                {
                    self.chrome.expanded = false;
                    self.chrome.reveal_top = false;
                    self.window.request_redraw();
                }
            }
            WindowEvent::MouseInput { button, state, .. } => {
                if *button == MouseButton::Left
                    && state.is_pressed()
                    && let Some(edge) = self.edge()
                {
                    let _ = self.window.drag_resize_window(edge);
                    return false;
                }
                if self.mouse(*button, *state) {
                    return false;
                }
            }
            WindowEvent::Ime(ime) if self.focused_ime().is_some() => {
                use libservo::ImeEvent;
                use winit::event::Ime;
                match ime {
                    Ime::Commit(text) => {
                        self.input(InputEvent::Ime(ImeEvent::Commit(text.clone())))
                    }
                    Ime::Preedit(text, range) if !text.is_empty() => {
                        self.input(InputEvent::Ime(ImeEvent::Update(text.clone(), *range)))
                    }
                    // Windows emits Disabled after WM_IME_ENDCOMPOSITION, even
                    // after a successful Commit. Dismissed makes Servo blur the
                    // focused input. An empty update cancels only a pending
                    // composition and Servo ignores it after a completed commit.
                    #[cfg(windows)]
                    Ime::Disabled => {
                        self.input(InputEvent::Ime(ImeEvent::Update(String::new(), None)))
                    }
                    #[cfg(not(windows))]
                    Ime::Disabled => self.input(InputEvent::Ime(ImeEvent::Dismissed)),
                    _ => {}
                }
                return false;
            }
            WindowEvent::KeyboardInput { event, .. } if self.key(event) => return self.exiting,
            _ => {}
        }
        self.chrome.event(&self.window, event);
        false
    }
}

fn wheel_pixels(delta: MouseScrollDelta) -> WheelDelta {
    // Match servoshell's desktop line step. Trackpads already report physical pixels.
    const STEP: f64 = 76.0;
    let (x, y) = match delta {
        MouseScrollDelta::LineDelta(x, y) => (f64::from(x) * STEP, f64::from(y) * STEP),
        MouseScrollDelta::PixelDelta(p) => (p.x, p.y),
    };
    WheelDelta {
        x,
        y,
        z: 0.0,
        mode: WheelMode::DeltaPixel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_keeps_fractional_pixels_and_converts_lines_once() {
        let pixels = wheel_pixels(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
            -0.5, 3.25,
        )));
        assert_eq!((pixels.x, pixels.y), (-0.5, 3.25));
        let lines = wheel_pixels(MouseScrollDelta::LineDelta(0.5, -1.0));
        assert_eq!((lines.x, lines.y), (38.0, -76.0));
    }
}

#[cfg(all(test, target_os = "windows"))]
#[path = "window_test.rs"]
mod window_test;
