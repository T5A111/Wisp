use super::delegate::Event;
use super::film::Film;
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
    /// Native views of other tabs that go on playing, by tab.
    resting: Vec<(u64, super::drm_host::DrmHost)>,
    fine_timers: bool,
    mount_token: u64,
    secondary: Option<Secondary>,
    dark: super::dark::Dark,
    capture_side: bool,
    skip_release: bool,
    film: Option<Film>,
    #[cfg(windows)]
    logins: super::logins::Logins,
    #[cfg(windows)]
    shelf: super::pdf::Shelf,
    /// Only taken while it works.
    #[cfg(windows)]
    translator: Option<super::translate::Translator>,
    #[cfg(windows)]
    print: Option<super::print::Job>,
    #[cfg(windows)]
    prints: u64,
    watching: Option<libservo::WebViewId>,
    display_kept: bool,
    cursor_hidden: bool,
    // Fields drop in declaration order. Servo shuts down while the surfman
    // surface and its native window are still valid on the event-loop thread.
    chrome: Chrome,
    delegate: Rc<Delegate>,
    page_ime: bool,
    view: WebView,
    tabs: Tabs,
    pending: Rc<RefCell<Vec<(WebView, libservo::WebViewId)>>>,
    exiting: bool,
    /// Start again after this window has closed.
    restart: bool,
    #[cfg(windows)]
    pub updates: crate::browser::updates::Updates,
    #[cfg(windows)]
    sync: crate::browser::sync::Sync,
    content: Rc<OffscreenRenderingContext>,
    viewport: Viewport,
    repaint: Option<Instant>,
    animation_due: Option<Instant>,
    scroll_due: Option<Instant>,
    heap: super::heap::Tidy,
    occluded: bool,
    suspended: bool,
    capture: Option<bool>,
    shortcuts: HashSet<KeyCode>,
    dropped: Vec<std::path::PathBuf>,
    site_content: Rc<libservo::UserContentManager>,
    grants: Option<Rc<libservo::UserScript>>,
    profile: Option<std::path::PathBuf>,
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
    /// When the page itself was painted, to find pictures that came late.
    #[cfg(test)]
    paint_times: Vec<Instant>,
    servo: Servo,
    // Keep exclusive ownership until Servo finishes flushing this profile.
    _profile_lock: Option<std::fs::File>,
    context: Rc<WindowRenderingContext>,
    window: Rc<Window>,
    cursor: DevicePoint,
    drawable: bool,
    pub modifiers: ModifiersState,
}

/// Whether the keyboard belongs to the window. Tests may have to do without it while somebody
/// uses the computer.
fn in_front(window: &Window) -> bool {
    window.has_focus() || (cfg!(test) && std::env::var_os("WISP_TEST_FOCUS").is_some())
}

/// See `GRANTED` in the engine (vendor/servo-script/dom/userscripts.rs).
fn granted(sites: String) -> Rc<libservo::UserScript> {
    let name = std::path::PathBuf::from("wisp-notifications");
    Rc::new(libservo::UserScript::new(sites, Some(name)))
}

impl ServoHost {
    pub fn new(events: &ActiveEventLoop, waker: Waker, url: Url) -> Result<Self, Box<dyn Error>> {
        let attrs = Window::default_attributes()
            .with_title(crate::browser::users::caption())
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
        #[cfg(windows)]
        let attrs = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            let icon =
                |side| winit::window::Icon::from_resource(1, Some(PhysicalSize::new(side, side)));
            attrs
                .with_window_icon(icon(32).ok())
                .with_taskbar_icon(icon(256).ok())
        };
        #[cfg(test)]
        let attrs = window_test::beside(events, attrs);
        let window = Rc::new(events.create_window(attrs)?);
        #[cfg(windows)]
        super::frame::fit(&window);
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
        // The driver of NVIDIA runs OpenGL on a thread of its own. While it does, the
        // memory that it keeps for each other thread of the program, 73 KB, is not freed
        // when that thread ends, and every page has some. Messages that have to come in
        // order stop that. There are none to come. But then the thread with the window has to
        // stay until the program ends, or the driver waits for itself. It is the main one,
        // but not in tests, so they only do this if asked to.
        #[cfg(windows)]
        let in_order = if cfg!(test) {
            std::env::var_os("WISP_TEST_GL_ORDER").is_some()
        } else {
            std::env::var_os("WISP_GL_THREAD").is_none()
        };
        #[cfg(windows)]
        if in_order {
            use egui_glow::glow::*;
            let gl = context.glow_gl_api();
            // SAFETY: The context is current and knows the functions.
            unsafe {
                if gl.supports_debug() {
                    gl.debug_message_control(DONT_CARE, DONT_CARE, DONT_CARE, &[], false);
                    gl.enable(DEBUG_OUTPUT);
                    gl.enable(DEBUG_OUTPUT_SYNCHRONOUS);
                    gl.get_error();
                }
            }
        }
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
        #[cfg(windows)]
        let updates = crate::browser::updates::Updates::new(tabs.db.option("updates") != Some(0));
        #[cfg(all(windows, not(test)))]
        {
            let proxy = waker.proxy.clone();
            if !crate::browser::private::on() {
                let block = tabs.db.option("block") != Some(0);
                updates.watch(&tabs.runtime, proxy.clone(), block);
                crate::browser::default_app::follow();
            }
            tabs.runtime.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let _ = proxy.send_event(Event::Proven);
            });
        }
        #[cfg(all(windows, not(test)))]
        if !crate::browser::private::on() {
            if let Err(e) = crate::browser::inbox::listen(&tabs.runtime, waker.proxy.clone()) {
                eprintln!("Links from other programs: {e}");
            }
            crate::browser::users::opened(&window);
        }
        let proxy = waker.proxy.clone();
        net::wisp_downloads::set_sink(Box::new(move |download| {
            let _ = proxy.send_event(Event::Download(download));
        }));
        #[cfg(test)]
        if std::env::var_os("WISP_TEST_SOUND").is_none() {
            // SAFETY: Windows-only.
            unsafe { std::env::set_var("WISP_TEST_QUIET", "1") };
        }
        let proxy = waker.proxy.clone();
        servo_media_player::sound::set_sink(Box::new(move |view, on| {
            let _ = proxy.send_event(Event::Sound(view, on));
        }));
        tabs.downloads.folder = tabs.db.text_option("download_folder").map(Into::into);
        #[cfg(windows)]
        let shelf = super::pdf::Shelf::new(waker.proxy.clone());
        #[cfg(windows)]
        {
            let shelf = shelf.clone();
            net::wisp_downloads::set_viewer(Box::new(move |download| shelf.open(download)));
        }
        let home = url.as_str() == "wisp:home";
        let url = if home {
            Url::parse("about:blank")?
        } else {
            url
        };
        chrome
            .home
            .load(&chrome.gui.egui_ctx, &tabs.db, chrome.layout.color_icons)?;
        fonts::set_user_fonts(tabs.db.fonts());
        chrome.engine = tabs.db.option("engine").unwrap_or(0).min(2) as usize;
        chrome.bookmarks = tabs.db.bookmarks()?;
        chrome.settings.load_users();
        #[cfg(windows)]
        {
            chrome.settings.updates = Some(updates.clone());
        }
        #[cfg(windows)]
        let sync = {
            let proxy = waker.proxy.clone();
            let (sync, status) = crate::browser::sync::Sync::new(&tabs.db, move |report| {
                let _ = proxy.send_event(Event::Sync(report));
            });
            chrome.settings.sync = status;
            sync
        };
        let delegate = Rc::new_cyclic(|owner| Delegate {
            prompts: Default::default(),
            troubles: Default::default(),
            files: Default::default(),
            permissions: tabs.permissions.clone(),
            location: Default::default(),
            clipboard: Rc::new(super::clipboard::PageClipboard::new(owner.clone())),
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
            dom_indexeddb_enabled: true,
            dom_serviceworker_enabled: true,
            // Reading the clipboard and every feature below ask the user first.
            dom_async_clipboard_enabled: true,
            dom_geolocation_enabled: true,
            dom_notification_enabled: true,
            dom_permissions_enabled: true,
            // Typing in the editors of web pages.
            dom_exec_command_enabled: true,
            dom_composition_event_enabled: true,
            // Many sites style their components this way.
            dom_adoptedstylesheet_enabled: true,
            // Prefer Servo's geometry and observer lifecycle in every realm.
            // Keep the previous script implementation for comparison tests.
            dom_intersection_observer_enabled: !fallback,
            layout_css_font_variations_enabled: true,
            layout_css_aspect_ratio_enabled: true,
            layout_css_webkit_text_fill_color_enabled: true,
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
        #[cfg(test)]
        let prefs = {
            // "name=value;name=value", to compare settings without rebuilding.
            let mut prefs = prefs;
            for pair in std::env::var("WISP_TEST_PREFS")
                .unwrap_or_default()
                .split(';')
            {
                if let Some((name, value)) = pair.split_once('=') {
                    let value = value.parse().map_or_else(
                        |_| libservo::PrefValue::from_booleanish_str(value),
                        libservo::PrefValue::UInt,
                    );
                    prefs.set_value(name, value);
                }
            }
            prefs
        };
        let mut opts = libservo::Opts::default();
        // By default the program ends with the first page that fails, for automated tests.
        opts.hard_fail = false;
        #[cfg(windows)]
        if crate::engine::sandbox::wanted(&tabs.db) {
            let proxy = waker.proxy.clone();
            let ready = crate::engine::sandbox::prepare(move |view, on| {
                let _ = proxy.send_event(Event::Sound(view, on));
            });
            opts.multiprocess = ready.is_ok();
            // A browser that does not open helps nobody. The settings show it as well.
            if let Err(error) = ready {
                eprintln!("Sandbox: {error}");
                let text = "無法啟用網頁沙箱，這次不使用沙箱".into();
                chrome.note = Some((Instant::now(), text));
            }
        } else {
            #[cfg(not(test))]
            crate::engine::sandbox::list_plugins();
        }
        let mut profile_lock = None;
        #[cfg(test)]
        let profile = std::env::var_os("WISP_TEST_PROFILE_7B").map(std::path::PathBuf::from);
        #[cfg(not(test))]
        let profile = if cfg!(windows) && !crate::browser::private::on() {
            use crate::browser::users;
            let folder = users::folder(users::current());
            Some(
                folder
                    .ok_or("Missing local profile directory")?
                    .join("Servo"),
            )
        } else {
            None
        };
        if let Some(dir) = &profile {
            std::fs::create_dir_all(dir)?;
            // Only one process may use the folder. It was locked at the start.
            profile_lock = crate::browser::users::take_lock();
            #[cfg(not(test))]
            if profile_lock.is_none() {
                return Err("Wisp 的網站資料夾已被其他執行個體使用".into());
            }
            opts.storage_directory = Some(dir.clone());
        }
        let _ = servo_constellation::WISP_INTERRUPT_SCRIPT.set(crate::engine::sandbox::interrupt);
        let builder = ServoBuilder::default().opts(opts).preferences(prefs);
        #[cfg(windows)]
        let desk = super::translate::Desk::default();
        #[cfg(windows)]
        let builder = {
            let mut protocols = libservo::protocol_handler::ProtocolRegistry::default();
            protocols
                .register(super::pdf::SCHEME, shelf.clone())
                .map_err(|error| format!("{error:?}"))?;
            protocols
                .register(super::translate::SCHEME, desk.clone())
                .map_err(|error| format!("{error:?}"))?;
            builder.protocol_registry(protocols)
        };
        #[cfg(windows)]
        let translator = Some(super::translate::Translator::new(
            delegate.waker.proxy.clone(),
            desk,
        ));
        let servo = builder.event_loop_waker(Box::new(waker)).build();
        servo.set_delegate(delegate.clone());
        let site_content = Rc::new(libservo::UserContentManager::new(&servo));
        let grants = tabs.permissions.notifying().map(granted);
        if let Some(script) = &grants {
            site_content.add_script(Rc::clone(script));
        }
        site_content.add_script(Rc::new(include_str!("notifications.js").into()));
        #[cfg(windows)]
        site_content.add_script(Rc::new(include_str!("print_page.js").into()));
        site_content.add_script(Rc::new(include_str!("tab_guard.js").into()));
        site_content.add_script(Rc::new(include_str!("files.js").into()));
        site_content.add_script(Rc::new(include_str!("select_focus.js").into()));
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
        #[cfg(windows)]
        site_content.add_script(Rc::new(super::router::script().into()));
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
        chrome.settings.scripts.load(&tabs.db);
        chrome.settings.scripts.mount(&site_content);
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
            .clipboard_delegate(delegate.clipboard.clone())
            .geolocation_delegate(delegate.location.clone())
            .build();
        tabs.active = tabs.insert(view.clone(), url.clone());
        if native {
            tabs.items[0].enter_native(url);
        }
        tabs.items[0].home = home;
        let resume = tabs.resume;
        if !tabs.recovery.is_empty() && !resume {
            chrome.open_recovery();
        }
        delegate.active.set(Some(view.id()));
        view.set_focused(!native && !chrome.modal() && in_front(&window));
        servo.spin_event_loop();
        window.request_redraw();
        let dark = super::dark::Dark::new(&tabs.db);
        let mut host = Self {
            native: None,
            resting: Vec::new(),
            fine_timers: false,
            mount_token: 0,
            #[cfg(test)]
            gpu_probe: None,
            #[cfg(test)]
            direct_copy: std::env::var("WISP_TEST_9E").as_deref() == Ok("direct"),
            secondary: None,
            dark,
            capture_side: false,
            skip_release: false,
            film: None,
            #[cfg(windows)]
            logins: Default::default(),
            #[cfg(windows)]
            shelf,
            #[cfg(windows)]
            translator,
            #[cfg(windows)]
            print: None,
            #[cfg(windows)]
            prints: 0,
            watching: None,
            heap: Default::default(),
            display_kept: false,
            cursor_hidden: false,
            chrome,
            delegate,
            page_ime: false,
            tabs,
            pending,
            exiting: false,
            restart: false,
            #[cfg(windows)]
            updates,
            #[cfg(windows)]
            sync,
            viewport,
            content,
            repaint: None,
            animation_due: None,
            scroll_due: None,
            occluded: false,
            suspended: false,
            capture: None,
            shortcuts: HashSet::new(),
            dropped: vec![],
            view,
            site_content,
            grants,
            profile,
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
            #[cfg(test)]
            paint_times: Vec::new(),
            servo,
            _profile_lock: profile_lock,
            context,
            window,
            cursor: DevicePoint::new(-1., -1.),
            drawable: size.width > 0 && size.height > 0,
            modifiers: ModifiersState::empty(),
        };
        if resume {
            // A link that started Wisp stays in front.
            let link = (!home).then_some(host.tabs.active);
            host.action(Action::RecoverSession);
            host.chrome.home.focus = false;
            if let Some(id) = link {
                host.activate(id);
            }
        }
        Ok(host)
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

    /// Keep the page request panel in step with the queue. Browser panels and
    /// address editing take priority, and the request returns after them.
    fn sync_prompt(&mut self) {
        let native = self.tabs.current().native();
        let waiting = !native
            && self
                .delegate
                .prompts
                .borrow_mut()
                .first(|id| self.delegate.shows(id))
                .is_some();
        if waiting && !self.chrome.modal() && !self.chrome.editing {
            self.chrome.open_prompt();
        } else if !waiting && self.chrome.prompting() {
            self.chrome.blur();
        } else {
            return;
        }
        self.sync_focus(in_front(&self.window));
        self.pump();
    }

    fn page_input_ready(&self) -> bool {
        !self.tabs.current().native()
            && in_front(&self.window)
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
        // Servo withdraws a dropdown as soon as its element loses focus. Keys
        // still go to the panel because page_input_ready excludes every modal.
        let picking = self.chrome.prompting()
            && self
                .delegate
                .prompts
                .borrow_mut()
                .first(|id| self.delegate.shows(id))
                .is_some_and(|p| matches!(p.kind, super::prompts::Kind::Select { .. }));
        let enabled = !self.tabs.current().native()
            && focused
            && (picking || !self.chrome.modal())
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
        // A page on its way to the printer needs its frames, also when hidden.
        if self.covered() {
            return;
        }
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
        let keep = !self.suspended && self.watching.is_some_and(|id| self.delegate.shows(id));
        if std::mem::replace(&mut self.display_kept, keep) != keep {
            super::film::keep_display(keep);
        }
        #[cfg(windows)]
        let login_due = {
            let (due, look) = self.logins.poll();
            if let Some(id) = look {
                self.look_for_login(id);
            }
            due
        };
        #[cfg(not(windows))]
        let login_due: Option<Instant> = None;
        #[cfg(windows)]
        let translate_due = self.translate();
        #[cfg(not(windows))]
        let translate_due: Option<Instant> = None;
        let rest_due = self.keep_resting();
        let pages = self.tabs.items.iter().filter(|t| t.live().is_some());
        let sound = self.tabs.items.iter().any(|t| t.audible);
        let heap_due = self.heap.poll(pages.count(), keep || sound);
        let copy_due = copy_due
            .into_iter()
            .chain(login_due)
            .chain(translate_due)
            .chain(rest_due)
            .chain(heap_due)
            .min();
        if self.suspended {
            self.set_fine_timers(false);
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
        self.set_fine_timers(active || keep);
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
        if self.scroll_due.is_some_and(|t| t <= now) {
            self.scroll_due = None;
            self.tabs.capture_scroll(self.tabs.active);
        }
        if redraw {
            self.window.request_redraw();
        }
        self.repaint
            .into_iter()
            .chain(self.animation_due)
            .chain(self.scroll_due)
            .chain(copy_due)
            .min()
            .map_or(ControlFlow::Wait, ControlFlow::WaitUntil)
    }

    fn set_fine_timers(&mut self, on: bool) {
        if std::mem::replace(&mut self.fine_timers, on) != on {
            super::film::fine_timers(on);
        }
    }

    /// Leave the native view of the current tab. Music goes on.
    fn rest_native(&mut self) {
        if let Some(mut host) = self.native.take()
            && host.playing()
        {
            host.sync(self.viewport, false);
            host.quiet = None;
            self.resting.push((self.tabs.active, host));
        }
    }
    /// Close native views whose tab is gone or that have been silent for long.
    fn keep_resting(&mut self) -> Option<Instant> {
        const QUIET: std::time::Duration = std::time::Duration::from_secs(300);
        let tabs = &self.tabs;
        self.resting.retain(|(id, host)| {
            tabs.items.iter().any(|t| t.id == *id && t.native())
                && host.quiet.is_none_or(|since| since.elapsed() < QUIET)
        });
        let quiet = self.resting.iter().filter_map(|(_, host)| host.quiet);
        quiet.min().map(|since| since + QUIET)
    }

    fn sync_viewport(&mut self) {
        let covered = self.covered();
        let scale = self.window.scale_factor() as f32;
        #[cfg(test)]
        let scale = self.chrome.test_dpi.unwrap_or(scale);
        let next = self.chrome.layout.viewport(
            self.context.size(),
            scale,
            self.chrome.immersive || self.film.is_some(),
        );
        let next = if let Some(side) = &mut self.secondary {
            let mut layout = PaneLayout::new(next, scale, side.ratio, side.layout.peek);
            match &self.film {
                Some(film) if film.view == Some(side.view.id()) => layout.right = next,
                Some(_) => {
                    layout.left = next;
                    // Outside the window, so nothing is drawn or clicked.
                    (layout.right.x, layout.right.y) = (next.size.width, next.size.height);
                }
                None => {}
            }
            if layout.right.size != side.layout.right.size {
                self.delegate.side_dirty.set(true);
                if !covered {
                    side.view.resize(layout.right.size);
                }
            }
            side.layout = layout;
            layout.left
        } else {
            next
        };
        if next.size != self.viewport.size {
            self.delegate.main_dirty.set(true);
            if !covered {
                self.view.resize(next.size);
            }
            self.pump();
        }
        self.viewport = next;
    }

    #[cfg(windows)]
    fn look_for_login(&mut self, id: libservo::WebViewId) {
        if let Some(i) = self.tabs.find(id)
            && !self.tabs.items[i].native()
            && let Some(view) = self.tabs.items[i].live()
        {
            let proxy = self.delegate.waker.proxy.clone();
            self.logins.moved(view, proxy);
        }
    }
    fn enter_film(&mut self, view: Option<libservo::WebViewId>) {
        if self.film.is_some() {
            return;
        }
        let restore = self.window.fullscreen().is_none();
        self.film = Some(Film { view, restore });
        self.chrome.enter_film();
        if restore {
            self.window
                .set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        self.sync_viewport();
        self.sync_focus(in_front(&self.window));
        self.window.request_redraw();
    }
    /// Give the window back. The page may be the one that left already.
    fn leave_film(&mut self, tell: bool) {
        let Some(film) = self.film.take() else {
            return;
        };
        if tell {
            match film.view {
                None => {
                    if let Some(native) = &self.native {
                        native.exit_fullscreen();
                    }
                }
                Some(id) if id == self.view.id() => self.view.exit_fullscreen(),
                Some(id) => {
                    if let Some(side) = self.secondary.as_ref().filter(|s| s.view.id() == id) {
                        side.view.exit_fullscreen();
                    }
                }
            }
        }
        self.chrome.leave_film();
        if film.restore {
            self.window.set_fullscreen(None);
        }
        self.sync_viewport();
        self.sync_native();
        self.window.request_redraw();
    }

    fn end_pane(&mut self) {
        self.leave_film(true);
        if let Some(side) = self.secondary.take() {
            self.delegate.prompts.borrow_mut().forget(side.view.id());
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
            .clipboard_delegate(self.delegate.clipboard.clone())
            .geolocation_delegate(self.delegate.location.clone())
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
        self.delegate.prompts.borrow_mut().forget(self.view.id());
        let active = self.tabs.active;
        self.resting.retain(|(id, _)| *id != active);
        self.native = None;
        self.chrome.blur();
        if self.tabs.drm.get() && super::router::eligible(&url) {
            self.end_pane();
            self.delegate.ime.set(None);
            let i = self.tabs.index(self.tabs.active);
            self.tabs.items[i].enter_native(url);
            // After a redirect Servo already shows the page, which must not go on unseen.
            if self.view.url().is_some_and(|u| super::router::eligible(&u)) {
                self.view.load(Url::parse("about:blank").unwrap());
            }
            self.sync_native();
        } else {
            self.tabs.navigate(url);
            if self.suspended {
                self.view.hide();
            }
            self.delegate.main_dirty.set(true);
            self.sync_focus(in_front(&self.window));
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
        if self.native.is_none()
            && let Some(i) = self
                .resting
                .iter()
                .position(|(id, _)| *id == self.tabs.active)
        {
            self.native = Some(self.resting.remove(i).1);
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
                Ok(host) => {
                    if self.tabs.current().muted {
                        host.mute(true);
                    }
                    self.native = Some(host);
                }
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
        // Closed and hibernated pages must not keep asking for the position.
        let (tabs, delegate) = (&self.tabs, &self.delegate);
        delegate
            .location
            .keep(|id| tabs.find(id).is_some() || delegate.shows(id));
        match event {
            Event::Route(id, url) if id == self.view.id() && !self.tabs.current().native() => {
                self.route(url);
            }
            Event::Native(token, url)
                if self.native.as_ref().is_some_and(|host| host.token == token) =>
            {
                if super::router::stays(&url) && self.tabs.drm.get() {
                    let i = self.tabs.index(self.tabs.active);
                    self.tabs.items[i].enter_native(url);
                } else {
                    self.route(url);
                }
            }
            Event::Native(token, url) => {
                if super::router::stays(&url)
                    && let Some((id, _)) = self.resting.iter().find(|(_, h)| h.token == token)
                    && let Some(tab) = self.tabs.items.iter_mut().find(|t| t.id == *id)
                {
                    tab.enter_native(url);
                }
            }
            Event::NativeOpen(token, url) => {
                match self.native.as_ref().filter(|host| host.token == token) {
                    Some(host) if super::router::stays(&url) => host.load(&url),
                    Some(_) => {
                        self.open_tab(url, false);
                    }
                    None => return false,
                }
            }
            Event::Sound(view, on) => {
                if let Some(i) = self.tabs.find(view) {
                    self.tabs.items[i].audible = on;
                }
            }
            #[cfg(windows)]
            Event::Open(url, taken) => {
                let _ = taken.send(());
                if let Some(url) = url {
                    self.leave_film(true);
                    if !self.chrome.recovering() {
                        self.chrome.blur();
                    }
                    self.open_tab(url, false);
                }
            }
            Event::NativeSound(token, on) => {
                let resting = self.resting.iter().find(|(_, h)| h.token == token);
                let tab = match (resting, &self.native) {
                    (Some((id, _)), _) => Some(*id),
                    (_, Some(host)) if host.token == token => Some(self.tabs.active),
                    _ => None,
                };
                if let Some(tab) = self.tabs.items.iter_mut().find(|t| Some(t.id) == tab) {
                    tab.audible = on;
                    self.window.request_redraw();
                }
                if let Some((_, host)) = self.resting.iter_mut().find(|(_, h)| h.token == token) {
                    host.quiet = (!on).then(Instant::now);
                }
                return false;
            }
            Event::Protected(id) => {
                if self.view.id() != id
                    || self.tabs.current().native()
                    || !self.tabs.drm.get()
                    || crate::browser::private::on()
                {
                    return false;
                }
                let site = self
                    .view
                    .url()
                    .filter(|url| url.scheme() == "https" && url.port().is_none());
                let Some(site) = site.as_ref().and_then(crate::browser::permissions::origin) else {
                    return false;
                };
                let feature = crate::browser::permissions::Feature::Protected;
                if self.tabs.permissions.get(&site, feature).is_none() {
                    let kind = super::prompts::Kind::Protected;
                    self.delegate.prompts.borrow_mut().push(id, site, kind);
                }
            }
            Event::NativeFullscreen(token, on)
                if self.native.as_ref().is_some_and(|host| host.token == token) =>
            {
                if on {
                    self.enter_film(None);
                } else if self.film.as_ref().is_some_and(|f| f.view.is_none()) {
                    self.leave_film(false);
                }
            }
            Event::NativeFullscreen(..) => return false,
            Event::Fullscreen(id, change) => {
                use super::film::Change;
                match change {
                    Change::Left => {
                        if self.film.as_ref().is_some_and(|f| f.view == Some(id)) {
                            self.leave_film(false);
                        }
                    }
                    _ if self.tabs.current().native() || self.tabs.current().home => {}
                    _ => {
                        let side = self.secondary.as_ref().filter(|s| s.view.id() == id);
                        let view = match side {
                            Some(side) => &side.view,
                            None if self.view.id() == id => &self.view,
                            // The user moved to another tab in the meantime.
                            None => {
                                if let Some(i) = self.tabs.find(id)
                                    && let Some(view) = self.tabs.items[i].live()
                                {
                                    view.exit_fullscreen();
                                }
                                return false;
                            }
                        };
                        if change == Change::Asked {
                            super::film::confirm(view, self.delegate.waker.proxy.clone());
                        } else {
                            self.enter_film(Some(id));
                        }
                    }
                }
                self.pump();
            }
            Event::Started(id) => {
                self.watching.take_if(|owner| *owner == id);
                #[cfg(windows)]
                {
                    self.logins.started(id);
                    self.shelf.started(id);
                }
            }
            #[cfg(windows)]
            Event::PrintSheets(id, sheets) => {
                if self.delegate.shows(id) {
                    self.print(id, Some(sheets));
                }
            }
            #[cfg(windows)]
            Event::PrintPage(id) => {
                if self.delegate.shows(id) {
                    self.print(id, None);
                }
            }
            #[cfg(windows)]
            Event::Print(id, step) => {
                self.printing(id, step);
                return false;
            }
            #[cfg(windows)]
            Event::Typing(id, secret) => {
                if self.view.id() == id && !self.tabs.current().native() {
                    let proxy = self.delegate.waker.proxy.clone();
                    self.logins.focused(&self.view, secret, proxy);
                }
                return false;
            }
            #[cfg(not(windows))]
            Event::Typing(..) => return false,
            #[cfg(windows)]
            Event::Fillable(id, users) => {
                if self.view.id() != id {
                    return false;
                }
                self.logins.offer = Some((id, users));
            }
            #[cfg(windows)]
            Event::Submitted(id, login) => {
                if self.view.id() == id {
                    self.logins.submitted(&self.view, login);
                }
                return false;
            }
            #[cfg(windows)]
            Event::Named(id, user) => {
                if self.view.id() == id {
                    self.logins.named(&self.view, user);
                }
                return false;
            }
            #[cfg(windows)]
            Event::SignedIn(id) => {
                if let Some((site, login, replaces)) = self.logins.signed_in(id)
                    && self.tabs.permissions.get(
                        site.label(),
                        crate::browser::permissions::Feature::Passwords,
                    ) != Some(false)
                {
                    let source = site.label().to_owned();
                    let kind = super::prompts::Kind::Save {
                        site,
                        user: login.user,
                        password: login.password,
                        replaces,
                    };
                    self.delegate.prompts.borrow_mut().push(id, source, kind);
                }
            }
            Event::Watching(id, on) => {
                if on {
                    self.watching = Some(id);
                } else if self.watching == Some(id) {
                    self.watching = None;
                }
                return false;
            }
            Event::Media(id) => {
                let side = self.secondary.as_ref().map(|s| &s.view);
                if let Some(view) = [Some(&self.view), side]
                    .into_iter()
                    .flatten()
                    .find(|v| v.id() == id)
                {
                    super::film::watching(view, self.delegate.waker.proxy.clone());
                } else if self.watching == Some(id) {
                    self.watching = None;
                }
                return false;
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
                for (child, parent) in queue {
                    let url = child
                        .url()
                        .unwrap_or_else(|| Url::parse("about:blank").unwrap());
                    let opener = self.tabs.find(parent).map(|i| self.tabs.items[i].id);
                    let id = self.tabs.insert(child, url);
                    self.tabs.items.last_mut().unwrap().opener = opener;
                    self.activate(id);
                }
            }
            Event::Closed(v) => {
                self.delegate.troubles.forget(v);
                if let Some(i) = self.tabs.find(v)
                    && !self.tabs.items[i].native()
                {
                    return self.action(Action::CloseTab(self.tabs.items[i].id));
                }
            }
            Event::Changed(id, complete) => {
                self.tabs.changed(id, complete);
                #[cfg(windows)]
                {
                    let url = self.page(id).and_then(WebView::url);
                    if let Some(url) = url {
                        self.shelf.moved(id, &url);
                    }
                    self.look_for_login(id);
                }
            }
            #[cfg(windows)]
            Event::Backup(outcome) => self.backup(outcome),
            #[cfg(windows)]
            Event::Sync(report) => {
                self.synced(report);
                return false;
            }
            Event::Library(outcome) => self.arrived(outcome),
            // Only the settings show it.
            Event::Updated if !self.tabs.current().settings => return false,
            Event::Updated => {}
            Event::Proven => {
                crate::browser::install::proven();
                return false;
            }
            Event::ScriptFound(url) => {
                let proxy = self.delegate.waker.proxy.clone();
                self.tabs.runtime.spawn(async move {
                    let offer = crate::browser::scripts::fetch(url).await.map(Box::new);
                    let _ = proxy.send_event(Event::ScriptFetched(offer));
                });
                return false;
            }
            Event::ScriptFetched(result) => {
                match result {
                    // Nothing covers the one the user looks at.
                    Ok(_) if self.chrome.settings.scripts.offer.is_some() => return false,
                    Ok(offer) => {
                        self.chrome.settings.scripts.offer = Some(*offer);
                        self.open_settings();
                        let ctx = self.chrome.gui.egui_ctx.clone();
                        self.chrome.settings.show_scripts(&ctx);
                    }
                    Err(error) => {
                        let text = format!("無法讀取腳本：{error}");
                        self.chrome.note = Some((Instant::now(), text));
                    }
                }
                self.window.request_redraw();
            }
            #[cfg(windows)]
            Event::Translate(step) => {
                let translator = self.translator.as_mut();
                let note = translator.and_then(|t| t.step(step, &self.tabs.runtime));
                let Some(note) = note else {
                    return false;
                };
                self.chrome.note = Some((Instant::now(), note));
                self.window.request_redraw();
            }
            Event::Reported(result) => {
                let text = match result {
                    Ok(_) => "已儲存。可在「設定 → 關於」開啟回報資料夾".into(),
                    Err(e) => format!("無法儲存回報：{e}"),
                };
                self.chrome.note = Some((Instant::now(), text));
                self.window.request_redraw();
            }
            Event::Rules(result) => {
                if result.is_ok() {
                    let block = self.tabs.db.option("block") != Some(0);
                    self.tabs.filter.reload(block);
                }
                self.chrome.settings.rules = result.err();
            }
            Event::Picked(token, paths) => {
                self.delegate.files.picked(token, paths);
                self.sync_focus(in_front(&self.window));
                self.pump();
            }
            Event::Download(download) => {
                let source = download.webview.and_then(|id| self.tabs.find(id));
                let asked = source.is_none_or(|i| self.tabs.items[i].id == self.tabs.active);
                self.tabs.save(download);
                // A window opened only for the download has nothing to show.
                if let Some(i) = source
                    && self.tabs.items[i].opener.is_some()
                    && self.tabs.items.len() > 1
                    && self.tabs.items[i].live().is_some_and(|view| {
                        view.url().is_none_or(|url| url.as_str() == "about:blank")
                    })
                {
                    let id = self.tabs.items[i].id;
                    self.action(Action::CloseTab(id));
                }
                if asked && !self.chrome.modal() && !self.chrome.editing {
                    self.chrome.act(Action::Downloads, &self.view);
                }
            }
            Event::Notified(id) => {
                if let Some(i) = self.tabs.find(id) {
                    self.window.set_minimized(false);
                    self.window.focus_window();
                    return self.action(Action::Select(self.tabs.items[i].id));
                }
            }
            Event::Idle(id, g) => {
                self.tabs
                    .idle(id, g, self.delegate.ime.get().map(|(owner, _, _)| owner));
                return false;
            }
            Event::Snapshot(id, g, url, snap) => self.tabs.snapshot(id, g, url, snap),
            Event::Scroll(id, url, xy) => {
                self.tabs.record_scroll(id, url, xy);
                return false;
            }
            _ => return false,
        }
        self.window.request_redraw();
        false
    }
    /// Pages that start from now on get the current notification permissions.
    fn sync_grants(&mut self) {
        if let Some(script) = self.grants.take() {
            self.site_content.remove_script(script);
        }
        if let Some(sites) = self.tabs.permissions.notifying() {
            let script = granted(sites);
            self.site_content.add_script(Rc::clone(&script));
            self.grants = Some(script);
        }
    }
    fn site_data(&self) -> Vec<libservo::SiteData> {
        let types = libservo::StorageType::all();
        let mut sites = self.servo.site_data_manager().site_data(types);
        // Servo does not list the origins that only registered a cache name.
        for name in crate::browser::site_registry::sites(self.profile.as_deref()) {
            if !sites.iter().any(|site| site.name() == name) {
                sites.push(libservo::SiteData::new(
                    name,
                    libservo::StorageType::empty(),
                ));
            }
        }
        sites.sort_by_key(libservo::SiteData::name);
        sites
    }
    fn remove_site_data(&mut self, target: Option<&str>) {
        let names = match target {
            Some(name) => vec![name.to_owned()],
            None => self.site_data().iter().map(|site| site.name()).collect(),
        };
        let sites: Vec<_> = names.iter().map(String::as_str).collect();
        self.servo
            .site_data_manager()
            .clear_site_data(&sites, libservo::StorageType::all());
        crate::browser::site_registry::clear(self.profile.as_deref(), target);
        self.tabs.permissions.forget(&self.tabs.db, target);
        self.sync_grants();
        // Cached responses can identify a visitor. Entries carry no site, so
        // removing one site's data clears the whole cache as well.
        self.servo.network_manager().clear_cache();
    }
    fn activate(&mut self, id: u64) {
        if id != self.tabs.active {
            self.rest_native();
            self.delegate.prompts.borrow_mut().leave(self.view.id());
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
                .clipboard_delegate(self.delegate.clipboard.clone())
                .geolocation_delegate(self.delegate.location.clone())
                .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
                .build()
        });
        if self.tabs.current().settings {
            self.chrome.settings.refresh();
        }
        self.delegate.active.set(Some(self.view.id()));
        if self.suspended {
            self.view.hide();
        }
        self.delegate.main_dirty.set(true);
        self.view
            .set_hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32));
        self.sync_native();
        self.sync_focus(in_front(&self.window));

        use crate::browser::users;
        self.window.set_title(
            &self
                .view
                .page_title()
                .map_or_else(users::caption, |t| users::title(&t)),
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
            .clipboard_delegate(self.delegate.clipboard.clone())
            .geolocation_delegate(self.delegate.location.clone())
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
    /// Show the settings, in the tab that already has them if there is one.
    fn open_settings(&mut self) {
        let open = self.tabs.local().find(|t| t.settings).map(|t| t.id);
        if let Some(id) = open {
            self.activate(id);
        } else {
            self.open_tab(Url::parse("about:blank").unwrap(), true);
            let tab = self.tabs.items.last_mut().unwrap();
            tab.settings = true;
            tab.title = "設定".into();
            self.chrome.home.focus = false;
        }
        self.chrome.settings.refresh();
        self.window.set_title(&crate::browser::users::title("設定"));
    }
    fn action(&mut self, action: Action) -> bool {
        #[cfg(windows)]
        if let Some(job) = &mut self.print {
            let covered = job.covers();
            if matches!(action, Action::Dismiss) && !self.chrome.modal() {
                job.cancel();
                self.uncover(covered);
                self.show_printing();
                return false;
            }
            if covered {
                return false;
            }
        }
        // Escape on a page request must release the waiting page.
        let action = if self.chrome.prompting() && matches!(action, Action::Dismiss) {
            Action::Answer(super::prompts::Reply::Cancel)
        } else {
            action
        };
        // A web-initiated close can invalidate a queued menu command.
        if let Action::Select(id)
        | Action::CloseTab(id)
        | Action::Pin(id)
        | Action::Mute(id)
        | Action::CopyUrl(id)
        | Action::Duplicate(id)
        | Action::MoveSpace(id, _)
        | Action::TabMenu(id, _)
        | Action::NameFolder(id, ..) = &action
            && !self.tabs.items.iter().any(|t| t.id == *id)
        {
            return false;
        }
        // Anything that needs the browser's own controls ends full screen.
        if self.film.is_some()
            && !matches!(
                action,
                Action::Dismiss | Action::Answer(_) | Action::Zoom(_) | Action::Match(_)
            )
        {
            self.leave_film(true);
            if matches!(action, Action::Fullscreen) {
                self.pump();
                return false;
            }
        }
        if matches!(action, Action::Dismiss) {
            // The user stays, for example because of a download.
            self.restart = false;
        }
        let closing = matches!(action, Action::Close)
            || (matches!(action, Action::CloseTab(_)) && self.tabs.items.len() == 1);
        if closing && self.tabs.downloads.active_count() > 0 {
            self.chrome.act(Action::ConfirmExit, &self.view);
            self.sync_native();
            self.sync_focus(in_front(&self.window));
            self.window.request_redraw();
            return false;
        }
        if self.chrome.modal() && !matches!(action, Action::Match(_)) {
            self.chrome.blur();
        }
        if matches!(action, Action::Back | Action::Forward | Action::Reload) {
            self.delegate.prompts.borrow_mut().forget(self.view.id());
        }
        match action {
            Action::Answer(reply) => {
                let delegate = self.delegate.clone();
                let decided = delegate
                    .prompts
                    .borrow_mut()
                    .answer(|id| delegate.shows(id), reply);
                if let Some((site, feature, allow)) = decided {
                    self.tabs
                        .permissions
                        .set(&self.tabs.db, &site, feature, Some(allow));
                    self.sync_grants();
                    if allow
                        && feature == crate::browser::permissions::Feature::Protected
                        && let Some(url) = self.view.url()
                        && super::router::eligible(&url)
                    {
                        self.route(url);
                    }
                }
            }
            #[cfg(windows)]
            Action::Fill(name) => {
                self.chrome.blur();
                self.logins.fill(&self.view, &name);
                self.sync_focus(in_front(&self.window));
            }
            Action::Private => {
                if let Err(e) = crate::browser::private::open() {
                    eprintln!("Private window: {e}");
                }
            }
            Action::Forget(site, feature) => {
                self.tabs
                    .permissions
                    .set(&self.tabs.db, &site, feature, None);
                self.sync_grants();
            }
            Action::OpenUrl(url) => {
                self.open_tab(url, false);
            }
            Action::AllowDownloads => {
                self.tabs.downloads.allow();
                self.window.request_redraw();
            }
            Action::Download(url) => {
                if self.tabs.current().native()
                    || self.tabs.current().home
                    || (self.tabs.drm.get() && super::router::eligible(&url))
                {
                    self.tabs.download(url);
                } else {
                    // Servo sends the page's cookies, and leaves the page in
                    // place because the response never becomes a document.
                    net::wisp_downloads::expect(url.clone());
                    self.view.load(url);
                }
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
                self.tabs.persist_session();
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
            Action::Print => {
                if self.tabs.current().home {
                    return false;
                }
                if let Some(native) = &self.native {
                    native.print();
                    return false;
                }
                #[cfg(windows)]
                {
                    let side = self.secondary.as_ref().filter(|side| side.focused);
                    let view = side.map_or(&self.view, |side| &side.view);
                    let id = view.id();
                    let sheets = view.url().and_then(|url| self.shelf.sheets(id, &url));
                    self.print(id, sheets);
                }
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
            Action::Isolate => {
                let on = crate::engine::sandbox::wanted(&self.tabs.db);
                self.tabs.db.set_option("isolate", u64::from(!on));
            }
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
            Action::Filter => {
                let enabled = !self.tabs.filter.enabled.get();
                self.tabs.filter.enabled.set(enabled);
                self.tabs.db.set_option("block", u64::from(enabled));
            }
            Action::Scripts(command) => {
                let scripts = &mut self.chrome.settings.scripts;
                if scripts.act(command, &self.tabs.db) {
                    scripts.mount(&self.site_content);
                }
            }
            #[cfg(windows)]
            Action::Translate => {
                let to = usize::try_from(self.tabs.db.option("translate-to").unwrap_or(0));
                let targets = super::translate::TARGETS;
                let to = to
                    .ok()
                    .and_then(|i| targets.get(i))
                    .unwrap_or(&targets[0])
                    .0;
                if let Some(translator) = &mut self.translator {
                    translator.toggle(&self.view, to);
                }
            }
            Action::TranslateTo(i) => self.tabs.db.set_option("translate-to", i),
            #[cfg(windows)]
            Action::ClearTranslate => {
                let cleared = self
                    .translator
                    .as_mut()
                    .map(super::translate::Translator::clear);
                let text = match cleared {
                    Some(Err(error)) => format!("無法刪除：{error}"),
                    _ => "已刪除翻譯資料".into(),
                };
                self.chrome.note = Some((Instant::now(), text));
                self.chrome.settings.refresh();
            }
            Action::DarkPages(mode) => {
                super::dark::set_mode(&self.tabs.db, mode);
                self.dark.load(&self.tabs.db);
            }
            Action::LightSite(host) => self.dark.toggle_site(&self.tabs.db, &host),
            Action::AllowAds(host) => {
                self.tabs.filter.toggle_site(&host);
                self.tabs
                    .db
                    .set_text_option("allow-ads", &self.tabs.filter.sites().join(" "));
                if !self.tabs.current().home {
                    self.chrome.note = Some((Instant::now(), "重新整理網頁後生效".into()));
                }
            }
            Action::Center => self.open_settings(),
            Action::Section(section) => {
                self.open_settings();
                let ctx = self.chrome.gui.egui_ctx.clone();
                self.chrome.settings.open(section, &ctx);
            }
            Action::Library(change) => self.change(change),
            Action::Mute(id) => {
                let on = self.tabs.mute(id);
                if let Some((_, host)) = self.resting.iter().find(|(tab, _)| *tab == id) {
                    host.mute(on);
                } else if let Some(host) = &self.native
                    && id == self.tabs.active
                {
                    host.mute(on);
                }
            }
            Action::Startup(resume) => self.tabs.db.set_option("startup", u64::from(resume)),
            Action::DownloadFolder(choice) => self.download_folder(choice),
            #[cfg(windows)]
            Action::DefaultBrowser => {
                if let Err(e) = crate::browser::default_app::choose() {
                    let text = format!("無法登記為瀏覽器：{e}");
                    self.chrome.note = Some((Instant::now(), text));
                }
            }
            #[cfg(windows)]
            Action::ManageUsers
            | Action::OpenUser(_)
            | Action::SaveUser(..)
            | Action::RemoveUser(_)
            | Action::Export { .. }
            | Action::PickBackup
            | Action::PickSync
            | Action::Sync(_)
            | Action::Import(..) => self.manage(action),
            Action::Engine(n) => {
                self.chrome.engine = n;
                self.tabs.db.set_option("engine", n as u64);
            }
            Action::SetFonts(chosen) => {
                self.tabs.db.set_fonts(&chosen);
                crate::engine::sandbox::set_fonts(chosen);
            }
            Action::SiteData | Action::RemoveData(_) => {
                if let Action::RemoveData(target) = action {
                    self.remove_site_data(target.as_deref());
                }
                self.chrome.settings.site_data = Default::default();
                self.chrome.settings.site_data.sites = self.site_data();
            }
            Action::Clear => {
                if let Err(e) = self.tabs.db.clear_history() {
                    eprintln!("Clear history: {e}");
                }
                self.chrome.history.clear();
                self.chrome.home.icons.clear();
            }
            Action::Delay(n) => {
                self.tabs.set_delay(n);
            }
            Action::RecoverSession => {
                if let Some(view) = self.tabs.restore_session(|url| {
                    WebViewBuilder::new(&self.servo, self.content.clone())
                        .user_content_manager(self.site_content.clone())
                        .url(url)
                        .delegate(self.delegate.clone())
                        .clipboard_delegate(self.delegate.clipboard.clone())
                        .geolocation_delegate(self.delegate.location.clone())
                        .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
                        .build()
                }) {
                    self.end_pane();
                    self.native = None;
                    self.capture = None;
                    self.delegate.ime.set(None);
                    self.view = view;
                    self.delegate.active.set(Some(self.view.id()));
                    if self.suspended || self.tabs.current().native() {
                        self.view.hide();
                    } else {
                        self.view.show();
                    }
                    self.delegate.main_dirty.set(true);
                    self.sync_native();
                }
            }
            Action::DiscardSession => {
                self.tabs.discard_recovery();
            }
            #[cfg(windows)]
            Action::CheckUpdate => {
                let proxy = self.delegate.waker.proxy.clone();
                self.updates.ask(&self.tabs.runtime, proxy);
            }
            #[cfg(windows)]
            Action::RenewRules => {
                self.chrome.settings.rules = None;
                let proxy = self.delegate.waker.proxy.clone();
                self.updates.ask_rules(&self.tabs.runtime, proxy);
            }
            #[cfg(windows)]
            Action::AutoUpdate(on) => {
                self.tabs.db.set_option("updates", u64::from(on));
                self.updates
                    .automatic
                    .store(on, std::sync::atomic::Ordering::Relaxed);
            }
            Action::Report => {
                if self.tabs.current().home || self.native.is_some() {
                    return false;
                }
                let side = self.secondary.as_ref().filter(|side| side.focused);
                let (view, content) = side.map_or((&self.view, &self.content), |side| {
                    (&side.view, &side.content)
                });
                let size = content.size();
                let picture = content.read_to_image(libservo::DeviceIntRect::from_origin_and_size(
                    libservo::DeviceIntPoint::zero(),
                    libservo::DeviceIntSize::new(size.width as i32, size.height as i32),
                ));
                let state = |on: bool| if on { "on" } else { "off" };
                let settings = format!(
                    "ad blocking: {}\nsandbox: {}",
                    state(
                        self.tabs.filter.enabled.get()
                            && view.url().is_some_and(|u| !self.tabs.filter.excepted(&u))
                    ),
                    state(super::sandbox::on()),
                );
                super::report::save(
                    view,
                    picture,
                    self.delegate.troubles.list(view.id()),
                    settings,
                    self.delegate.waker.proxy.clone(),
                );
            }
            Action::Reports => {
                if let Some(folder) = super::report::folder().filter(|folder| folder.is_dir()) {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn();
                }
            }
            Action::Licenses => {
                if let Some(folder) = crate::browser::install::licenses() {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn();
                }
            }
            Action::Restart => {
                self.restart = true;
                return self.action(Action::Close);
            }
            Action::Close | Action::ExitNow => {
                if self.restart {
                    self.tabs.db.set_option("resume_once", 1);
                    crate::browser::users::restart();
                }
                self.native = None;
                self.tabs.clean_shutdown(true);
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
                if t.settings {
                    self.open_settings();
                } else {
                    self.open_tab(t.url.clone(), t.home);
                }
            }
            Action::Undo => {
                if let Some(saved) = self.tabs.closed.pop() {
                    self.tabs.space = saved.space;
                    let id = self.open_tab(saved.url, saved.home);
                    let mut t = self.tabs.items.pop().unwrap();
                    t.folder = saved.folder;
                    t.pinned = saved.pinned;
                    if saved.settings {
                        t.settings = true;
                        t.title = "設定".into();
                        self.chrome.home.focus = false;
                    }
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
                    self.tabs.clean_shutdown(false);
                    return true;
                }
                let successor = (self.tabs.active == id).then(|| self.tabs.successor(id));
                if let Some(view) = self.tabs.items[self.tabs.index(id)].live() {
                    self.delegate.prompts.borrow_mut().forget(view.id());
                }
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
                    let remove = self.chrome.bookmarks.iter().any(|b| b.url == url);
                    let title = current.title.clone();
                    if let Err(e) = self.tabs.db.bookmark(&url, &title, remove) {
                        eprintln!("Bookmarks: {e}");
                    }
                    self.reload_bookmarks();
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
        self.sync_focus(in_front(&self.window));
        self.pump();
        self.window.request_redraw();
        false
    }

    fn compose(&mut self) -> bool {
        self.sync_prompt();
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
        let shown = self.secondary.as_ref().filter(|_| self.film.is_none());
        let pane = shown.map(|s| {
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
        let delegate = self.delegate.clone();
        let action = {
            let mut prompts = delegate.prompts.borrow_mut();
            let prompt = prompts.first(|id| delegate.shows(id)).map(|p| {
                let side = self.secondary.as_ref().filter(|s| s.view.id() == p.view);
                (p, side.map_or(prev, |s| s.layout.right))
            });
            #[cfg(windows)]
            {
                let offer = self.logins.offer.as_ref();
                self.chrome.fill = offer
                    .filter(|(id, _)| *id == self.view.id())
                    .map(|(_, users)| users.clone());
            }
            self.chrome
                .run(&self.window, &self.view, full, &self.tabs, pane, prompt)
        };
        if editing != self.chrome.editing {
            self.sync_focus(in_front(&self.window));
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
                self.paint_times.push(Instant::now());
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
        let mut hide = false;
        if self.over_page() && self.capture != Some(false) {
            let view = self
                .secondary
                .as_ref()
                .filter(|_| self.to_right())
                .map_or(&self.view, |s| &s.view);
            match super::film::cursor(view.cursor()) {
                Some(icon) => self.window.set_cursor(icon),
                None => hide = true,
            }
        }
        if std::mem::replace(&mut self.cursor_hidden, hide) != hide {
            self.window.set_cursor_visible(!hide);
        }
        self.sync_viewport();
        action.is_some_and(|a| self.action(a))
    }

    /// Tell the pages which theme they have.
    fn tell_theme(&mut self) {
        let dark = self.chrome.layout.dark(&self.window);
        if let Some(all) = self.dark.switched(dark) {
            crate::engine::sandbox::set_dark(all);
            let [r, g, b] = if all { pixels::dark::CANVAS } else { [1.; 3] };
            let color = [r, g, b, 1.].map(f64::from);
            self.servo.set_preference(
                "shell_background_color_rgba",
                libservo::PrefValue::from(color),
            );
        }
        let printed = self
            .print
            .as_ref()
            .and_then(|job| job.view())
            .map(WebView::id);
        for tab in &self.tabs.items {
            if let Some(view) = tab.live() {
                // Paper is white.
                let dark = dark && printed != Some(view.id());
                self.dark.tell(view, &tab.url, dark);
            }
        }
        if let Some(side) = &self.secondary {
            let url = side.view.url();
            let blank = || Url::parse("about:blank").unwrap();
            self.dark.tell(&side.view, &url.unwrap_or_else(blank), dark);
        }
        let ids: Vec<_> = self
            .tabs
            .items
            .iter()
            .filter_map(|t| Some(t.live()?.id()))
            .collect();
        self.dark.keep(|id| ids.contains(&id));
    }

    fn draw(&mut self) -> bool {
        if self.suspended {
            return false;
        }
        #[cfg(test)]
        let start = Instant::now();
        #[cfg(windows)]
        if !self.shelf.is_empty() {
            self.shelf.keep(|id| self.page(id).is_some());
        }
        self.tell_theme();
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
        // A minimized window can report the size of its former title bar. Laying the
        // page out for that would show when the window comes back.
        if self.drawable && self.window.is_minimized() != Some(true) {
            self.context.resize(size);
            self.sync_viewport();
            self.window.request_redraw();
        }
    }

    #[cfg(windows)]
    fn covered(&self) -> bool {
        self.print.as_ref().is_some_and(|job| job.covers())
    }
    #[cfg(not(windows))]
    fn covered(&self) -> bool {
        false
    }
    #[cfg(windows)]
    fn print(
        &mut self,
        id: libservo::WebViewId,
        sheets: Option<std::sync::Arc<super::pdf::Sheets>>,
    ) {
        use winit::raw_window_handle::RawWindowHandle;
        let (Some(view), None) = (self.page(id).cloned(), &self.print) else {
            return;
        };
        let owner = match self.window.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            _ => return,
        };
        let title = view.page_title().filter(|title| !title.is_empty());
        self.prints += 1;
        let proxy = self.delegate.waker.proxy.clone();
        let title = title.unwrap_or_else(|| "Wisp".into());
        self.print = super::print::Job::start(self.prints, owner, title, view, sheets, proxy);
        self.show_printing();
    }
    #[cfg(windows)]
    fn printing(&mut self, id: u64, step: super::print::Step) {
        use super::print::Step;
        let Some(job) = self.print.as_mut().filter(|job| job.id == id) else {
            return;
        };
        let covered = job.covers();
        if let Step::Done(result) = step {
            job.cancel();
            if let Err(error) = result {
                self.chrome.note = Some((Instant::now(), error));
            }
            self.uncover(covered);
            self.print = None;
        } else {
            job.step(step, &self.delegate.waker.proxy, &self.tabs.runtime);
            self.uncover(covered);
        }
        self.show_printing();
        self.pump();
    }
    #[cfg(windows)]
    fn show_printing(&mut self) {
        let job = self.print.as_ref();
        self.chrome.printing = job.map(|job| (job.text.clone(), job.covers()));
        self.window.request_redraw();
    }
    /// The window may have changed its size while the page was on paper.
    #[cfg(windows)]
    fn uncover(&mut self, covered: bool) {
        if covered && !self.covered() {
            self.view.resize(self.viewport.size);
            if let Some(side) = &self.secondary {
                side.view.resize(side.layout.right.size);
            }
            self.sync_servo_visibility();
            self.delegate.main_dirty.set(true);
            self.delegate.side_dirty.set(true);
        }
    }
    /// Paint the hidden page. Its pictures are for the printer.
    pub fn paint_covered(&self) {
        #[cfg(windows)]
        if let Some(view) = self
            .print
            .as_ref()
            .filter(|job| job.covers())
            .and_then(|job| job.view())
        {
            let dirty = if view.id() == self.view.id() {
                &self.delegate.main_dirty
            } else {
                &self.delegate.side_dirty
            };
            if dirty.replace(false) {
                view.paint();
            }
        }
    }
    /// An open page, in a tab or in the other pane.
    /// Go on with the translation of pages.
    #[cfg(windows)]
    fn translate(&mut self) -> Option<Instant> {
        let mut translator = self.translator.take()?;
        let due = translator.poll(
            |id| self.page(id),
            |id| !self.suspended && self.delegate.shows(id),
            |url| {
                let size = PhysicalSize::new(16, 16);
                let content = Rc::new(self.context.offscreen_context(size));
                let quiet = super::translate::Quiet(self.delegate.waker.proxy.clone());
                WebViewBuilder::new(&self.servo, content)
                    .url(url)
                    .delegate(Rc::new(quiet))
                    .build()
            },
        );
        self.tabs.translated = translator.translates(self.view.id());
        self.translator = Some(translator);
        due
    }
    fn page(&self, id: libservo::WebViewId) -> Option<&WebView> {
        match self.tabs.find(id) {
            Some(i) => self.tabs.items[i].live(),
            None => {
                let side = self.secondary.as_ref().map(|side| &side.view);
                side.filter(|view| view.id() == id)
            }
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
            && !self.covered()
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
    /// Files released over the page. No cursor event arrives during a drag.
    pub fn drop_files(&mut self) {
        let mut paths = std::mem::take(&mut self.dropped);
        paths.retain(|path| path.is_file());
        if paths.is_empty() || self.chrome.modal() {
            return;
        }
        #[cfg(windows)]
        if let Some(point) = super::files::cursor(&self.window) {
            self.cursor = point;
        }
        self.drop_at_cursor(paths);
    }
    fn drop_at_cursor(&mut self, paths: Vec<std::path::PathBuf>) {
        if !self.over_page() || self.tabs.current().native() || self.tabs.current().home {
            return;
        }
        let view = match &self.secondary {
            Some(side) if self.to_right() => &side.view,
            _ => &self.view,
        };
        self.delegate.files.offer(view, self.point(), paths);
        self.pump();
    }
    fn leave_page(&self) {
        self.input(InputEvent::MouseLeftViewport(
            MouseLeftViewportEvent::default(),
        ));
    }
    fn input(&self, event: InputEvent) {
        if let InputEvent::Keyboard(key) = &event
            && pastes(key)
        {
            self.delegate.clipboard.pasted.set(Some(Instant::now()));
        }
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
    fn scroll(&mut self, delta: MouseScrollDelta) {
        if self.over_page() {
            self.scroll_due = Some(Instant::now() + std::time::Duration::from_secs(2));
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
        #[cfg(windows)]
        if page && down && button == MouseButton::Left {
            let proxy = self.delegate.waker.proxy.clone();
            self.logins.submitting(&self.view, proxy);
        }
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
                KeyN if ctrl && shift => Some(Action::Private),
                KeyW if ctrl => Some(Action::CloseTab(self.tabs.active)),
                KeyH if ctrl => Some(Action::History),
                KeyJ if ctrl => Some(Action::Downloads),
                KeyO if ctrl && shift => Some(Action::Section(crate::ui::settings::BOOKMARKS)),
                KeyM if ctrl && shift => Some(Action::Mute(self.tabs.active)),
                Tab if ctrl => Some(Action::Select(self.tabs.relative(if shift {
                    -1
                } else {
                    1
                }))),
                KeyF if ctrl && shift => Some(Action::Immersive),
                KeyF if ctrl => Some(Action::Find),
                KeyP if ctrl => Some(Action::Print),
                Equal | NumpadAdd if ctrl => Some(Action::Zoom(1)),
                Minus | NumpadSubtract if ctrl => Some(Action::Zoom(-1)),
                Digit0 | Numpad0 if ctrl => Some(Action::Zoom(0)),
                Comma if ctrl => Some(Action::Center),
                F11 => Some(Action::Fullscreen),
                KeyK if ctrl => Some(Action::Search),
                Escape if self.chrome.modal() && !self.chrome.recovering() => Some(Action::Dismiss),
                Escape if self.chrome.printing.is_some() => Some(Action::Dismiss),
                Escape if self.film.is_some() => Some(Action::Fullscreen),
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
        #[cfg(windows)]
        if event.state.is_pressed() && event.logical_key == winit::keyboard::NamedKey::Enter {
            let proxy = self.delegate.waker.proxy.clone();
            self.logins.submitting(&self.view, proxy);
        }
        let key = page_key(&event.logical_key);
        let code = page_code(event.physical_key);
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
        if self.window.is_maximized() || self.window.fullscreen().is_some() {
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
                self.tabs.clean_shutdown(true);
                return true;
            }
            WindowEvent::DroppedFile(path) => {
                self.dropped.push(path.clone());
                // Windows reports each file separately, all before this wake.
                libservo::EventLoopWaker::wake(&self.delegate.waker);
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

/// winit and the UI Events specification share most key names. The space bar
/// is a character on the web, and the Windows key is called Meta.
fn page_key(key: &Key) -> libservo::Key {
    use winit::keyboard::NamedKey::{Space, Super};
    match key {
        Key::Character(s) => libservo::Key::Character(s.to_string()),
        Key::Named(Space) => libservo::Key::Character(" ".into()),
        Key::Named(Super) => libservo::Key::Named(libservo::NamedKey::Meta),
        Key::Named(n) => libservo::Key::Named(
            format!("{n:?}")
                .parse()
                .unwrap_or(libservo::NamedKey::Unidentified),
        ),
        Key::Dead(_) => libservo::Key::Named(libservo::NamedKey::Dead),
        _ => libservo::Key::Named(libservo::NamedKey::Unidentified),
    }
}

fn page_code(key: PhysicalKey) -> libservo::Code {
    match key {
        PhysicalKey::Code(KeyCode::SuperLeft) => libservo::Code::MetaLeft,
        PhysicalKey::Code(KeyCode::SuperRight) => libservo::Code::MetaRight,
        PhysicalKey::Code(c) => format!("{c:?}")
            .parse()
            .unwrap_or(libservo::Code::Unidentified),
        _ => libservo::Code::Unidentified,
    }
}

impl Drop for ServoHost {
    fn drop(&mut self) {
        // Servo joins its script threads next. Release any waiting dialog.
        self.delegate.prompts.borrow_mut().close();
        #[cfg(windows)]
        self.sync.finish();
    }
}

fn pastes(event: &KeyboardEvent) -> bool {
    use libservo::{Key, NamedKey};
    let key = &event.event;
    key.state == KeyState::Down
        && match &key.key {
            Key::Character(text) => {
                text.eq_ignore_ascii_case("v") && key.modifiers.contains(Modifiers::CONTROL)
            }
            Key::Named(NamedKey::Insert) => key.modifiers.contains(Modifiers::SHIFT),
            _ => false,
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

#[cfg(windows)]
#[path = "accounts.rs"]
mod accounts;
#[path = "library.rs"]
pub mod library;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_keys_use_web_names() {
        use winit::keyboard::NamedKey;
        assert_eq!(
            page_key(&Key::Named(NamedKey::Space)),
            libservo::Key::Character(" ".into())
        );
        assert_eq!(
            page_key(&Key::Named(NamedKey::Super)),
            libservo::Key::Named(libservo::NamedKey::Meta)
        );
        for named in [
            NamedKey::Enter,
            NamedKey::Tab,
            NamedKey::Backspace,
            NamedKey::Delete,
            NamedKey::Escape,
            NamedKey::Home,
            NamedKey::End,
            NamedKey::PageDown,
            NamedKey::ArrowLeft,
            NamedKey::Shift,
            NamedKey::Control,
            NamedKey::Alt,
            NamedKey::AltGraph,
            NamedKey::CapsLock,
            NamedKey::F5,
            NamedKey::Process,
        ] {
            assert_ne!(
                page_key(&Key::Named(named)),
                libservo::Key::Named(libservo::NamedKey::Unidentified),
                "{named:?}"
            );
        }
        for code in [
            KeyCode::Space,
            KeyCode::KeyA,
            KeyCode::NumpadEnter,
            KeyCode::SuperLeft,
        ] {
            assert_ne!(
                page_code(PhysicalKey::Code(code)),
                libservo::Code::Unidentified,
                "{code:?}"
            );
        }
    }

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
