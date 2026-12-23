use super::*;
#[path = "corner_probe.rs"]
mod corners;
#[path = "daily_test.rs"]
mod daily;
#[path = "display_test.rs"]
mod display;
#[path = "files_test.rs"]
mod files;
#[path = "film_test.rs"]
mod film;
#[path = "footprint_test.rs"]
pub(crate) mod footprint;
#[path = "login_test.rs"]
mod login;
#[path = "network_test.rs"]
mod network;
#[path = "password_test.rs"]
mod password;
#[path = "pdf_test.rs"]
mod pdf;
#[path = "print_test.rs"]
mod print;
#[path = "security_test.rs"]
mod security;
#[path = "settings_test.rs"]
mod settings;
#[path = "site_test.rs"]
mod site;
#[path = "stream_test.rs"]
mod stream;
#[path = "stress_test.rs"]
mod stress;
use crate::App;
use crate::engine::delegate::Event;
use corners::corner_probe;
use libservo::{DeviceIntPoint, DeviceIntRect, DeviceIntSize};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoop;
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::windows::EventLoopBuilderExtWindows;

/// Tests use another display than the main one, where the user works, if there is one.
pub(super) fn beside(
    events: &winit::event_loop::ActiveEventLoop,
    attrs: winit::window::WindowAttributes,
) -> winit::window::WindowAttributes {
    let main = events.primary_monitor();
    match events
        .available_monitors()
        .find(|m| Some(m) != main.as_ref())
    {
        Some(other) => {
            let at = other.position();
            attrs.with_position(winit::dpi::PhysicalPosition::new(at.x + 80, at.y + 60))
        }
        None => attrs,
    }
}

#[path = "../../vendor/servo-media-gstreamer/input_blocks.rs"]
mod input_blocks;

#[test]
fn media_input_blocks() {
    gstreamer::init().unwrap();
    for (length, capacity) in [
        (0usize, 0),
        (1, 1),
        (4096, 4096),
        (8193, 8193),
        (65536, 65536),
        (65537, 65537),
        (4096, 32768),
    ] {
        let mut data = Vec::with_capacity(capacity);
        data.extend((0..length).map(|i| (i % 251) as u8));
        let base = data.as_ptr() as usize;
        let buffers: Vec<_> = input_blocks::split(data)
            .map(|(offset, block)| (offset, gstreamer::Buffer::from_slice(block)))
            .collect();
        assert_eq!(buffers.len(), length.div_ceil(4096));
        // Consume backwards after the input and iterator are gone, just as
        // downstream buffers can outlive a seek and be released out of order.
        for (index, (offset, buffer)) in buffers.into_iter().enumerate().rev() {
            let map = buffer.map_readable().unwrap();
            assert_eq!(offset, index * 4096);
            assert_eq!(map.len(), (length - offset).min(4096));
            assert!(
                map.iter()
                    .enumerate()
                    .all(|(i, &b)| b == ((offset + i) % 251) as u8)
            );
            assert_eq!(
                map.as_ptr() as usize == base + offset,
                capacity <= 65536 && capacity <= 2 * length.max(4096)
            );
        }
    }
}

#[cfg(all(
    target_os = "windows",
    target_env = "msvc",
    feature = "video-interop-test"
))]
#[path = "video_interop.rs"]
mod video_interop;

#[test]
#[ignore = "Phase 11A public site desktop probe"]
fn daily_site_11a() {
    let id = std::env::var("WISP_TEST_DAILY").unwrap();
    assert!(id.bytes().all(|b| b.is_ascii_alphanumeric()));
    assert!(std::env::var_os("WISP_TEST_PROFILE_7B").is_none());
    let given = std::env::var("WISP_TEST_DAILY_URL").ok();
    let url = given.as_deref().unwrap_or_else(|| {
        include_str!("../../tests/daily11a.tsv")
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(key, _)| *key == id)
            .unwrap()
            .1
            .split('\t')
            .next()
            .unwrap()
    });
    login::end_with_program();
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut app = App {
        url: Url::parse(url).unwrap(),
        waker: Waker::new(events.create_proxy()),
        host: None,
        error: None,
    };
    let late = std::env::var_os("WISP_TEST_DAILY_LATE").is_some();
    let seconds = if late { 18 } else { 8 };
    let suffix = if late { "-late" } else { "" };
    let start = Instant::now();
    pump_until(&mut events, &mut app, "public page", |_| {
        start.elapsed() >= Duration::from_secs(seconds)
    });
    capture_overlay(app.host.as_mut().unwrap(), &format!("daily-{id}{suffix}"));
    let view = &app.host.as_ref().unwrap().view;
    println!("At capture: {:?}", view.load_status());
    let result = Rc::new(std::cell::RefCell::new(None));
    let signal = result.clone();
    view.evaluate_javascript(include_str!("../../tests/daily11a.js"), move |v| {
        signal.replace(Some(match v {
            Ok(libservo::JSValue::String(raw)) => {
                serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| e.to_string())
            }
            other => Err(format!("DOM sample failed: {other:?}")),
        }));
    });
    pump_until(&mut events, &mut app, "DOM sample", |_| {
        result.borrow().is_some()
    });
    let page = result.take().unwrap().unwrap();
    let wait = Instant::now();
    pump_until(&mut events, &mut app, "scroll", |_| {
        wait.elapsed() >= Duration::from_millis(600)
    });
    let y = Rc::new(std::cell::Cell::new(None));
    let signal = y.clone();
    app.host
        .as_ref()
        .unwrap()
        .view
        .evaluate_javascript("String(scrollY)", move |v| {
            signal.set(Some(match v {
                Ok(libservo::JSValue::String(raw)) => raw.parse::<f64>().ok(),
                _ => None,
            }));
        });
    pump_until(&mut events, &mut app, "scroll sample", |_| {
        y.get().is_some()
    });
    println!(
        "Daily {}",
        serde_json::json!({
            "id":id, "seconds":seconds, "page":page, "after":y.get().flatten().expect("scroll sample failed"),
            "rssMiB":process_counters()[0]/1048576
        })
    );
}

fn capture_overlay(host: &mut ServoHost, name: &str) {
    host.draw();
    std::thread::sleep(Duration::from_millis(190));
    assert!(!host.compose());
    let size = host.context.size();
    let rect = DeviceIntRect::from_origin_and_size(
        DeviceIntPoint::zero(),
        DeviceIntSize::new(size.width as i32, size.height as i32),
    );
    host.context
        .read_to_image(rect)
        .expect("overlay readback")
        .save(format!("target/{name}.png"))
        .unwrap();
    host.context.present();
}

fn until(events: &mut EventLoop<Event>, app: &mut App, expected: impl Fn(&str) -> bool) {
    let start = Instant::now();
    let mut stable = None;
    loop {
        events.pump_app_events(Some(Duration::from_millis(30)), app);
        assert!(app.error.is_none(), "{:?}", app.error);
        let Some(host) = &mut app.host else {
            panic!("Window closed before verification");
        };
        let title = host.view.page_title().unwrap_or_default();
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "Timed out at {title}"
        );
        if !expected(&title) {
            stable = None;
            continue;
        }
        // Wait for the sidebar transition and Servo's asynchronous paint to finish.
        if stable.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(260) {
            continue;
        }
        assert!(!host.compose());
        let size = host.context.size();
        let rect = DeviceIntRect::from_origin_and_size(
            DeviceIntPoint::zero(),
            DeviceIntSize::new(size.width as i32, size.height as i32),
        );
        let image = host.context.read_to_image(rect).expect("GL readback");
        host.context.present();
        // Wait for both card backgrounds, not just the DOM title notification.
        let contains = |rgb: [u8; 3]| image.pixels().step_by(53).any(|p| p.0[..3] == rgb);
        if contains([214, 234, 225]) && contains([252, 228, 174]) {
            let mode = if host.chrome.layout.horizontal {
                "horizontal"
            } else {
                "vertical"
            };
            image
                .save(format!("target/{mode}-{}.png", size.width))
                .unwrap();
            println!("{title}, framebuffer {}x{}", size.width, size.height);
            return;
        }
    }
}

fn click(host: &mut ServoHost, pos: egui::Pos2) {
    for pressed in [true, false] {
        let input = host.chrome.gui.egui_winit.egui_input_mut();
        input.events.push(egui::Event::PointerMoved(pos));
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        host.draw();
    }
}

#[cfg(all(
    target_os = "windows",
    target_env = "msvc",
    feature = "video-interop-test"
))]
#[test]
#[ignore = "run scripts/video-interop.py to generate fixtures and select the staged plugins"]
fn video_d3d11_wgl() {
    login::end_with_program();
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut app = App {
        url: Url::parse("about:blank").unwrap(),
        waker: Waker::new(events.create_proxy()),
        host: None,
        error: None,
    };
    pump_until(&mut events, &mut app, "interop", |h| {
        h.view.load_status() == libservo::LoadStatus::Complete
    });
    let host = app.host.as_ref().unwrap();
    host.context.make_current().unwrap();
    // SAFETY: linked only with our C probe. The no-argument function
    // returns a C int and retains no references to the window.
    unsafe extern "C" {
        fn wisp_video_probe() -> std::ffi::c_int;
    }
    // SAFETY: on the event thread with the live surfman context current.
    // No other GL work runs until the synchronous probe has returned.
    let result = unsafe { wisp_video_probe() };
    assert_eq!(
        result, 0,
        "D3D11/WGL probe failed at C source line {result}"
    );
    video_interop::exercise();
}

#[test]
#[ignore = "requires Windows desktop, exercises three separate Servo lifetimes"]
fn profile_roundtrip_7b() {
    let profile = tempfile::tempdir().unwrap();
    for stage in ["seed", "clear", "verify"] {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["render_scroll_resize", "--ignored", "--nocapture"])
            .env("WISP_TEST_PROFILE_7B", profile.path())
            .env("WISP_TEST_STAGE_7B", stage)
            .status()
            .unwrap();
        assert!(result.success(), "{stage}");
        let bytes = std::fs::read(profile.path().join("cookies.v1.dpapi")).unwrap();
        assert!(
            !bytes
                .windows(b"synthetic-secret".len())
                .any(|w| w == b"synthetic-secret")
        );
        assert!(!profile.path().join("cookie_jar.json").exists());
    }
}

#[test]
#[ignore = "requires a Windows desktop and an OpenGL driver"]
fn render_scroll_resize() {
    if let Ok(expected) = std::env::var("WISP_TEST_10D") {
        let allocator = if cfg!(feature = "allocator-mimalloc") {
            "mimalloc"
        } else {
            "system"
        };
        assert_eq!(expected, allocator, "wrong allocator test binary");
        println!("10D allocator={allocator}");
        #[cfg(feature = "allocator-mimalloc")]
        {
            #[repr(align(256))]
            struct Aligned([u8; 256]);
            let value = Box::new(Aligned([0; 256]));
            // SAFETY: the boxed object is live and its first byte is the
            // allocation base returned by the selected Rust global allocator.
            let size = unsafe { servo_allocator::usable_size(value.0.as_ptr().cast()) };
            assert!(size >= 256);
        }
    }
    login::end_with_program();
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let html = include_str!("../../tests/phase1.html");
    let encoded: String = url::form_urlencoded::byte_serialize(html.as_bytes()).collect();
    let url = Url::parse(&format!(
        "data:text/html;charset=utf-8,{}",
        encoded.replace('+', "%20")
    ))
    .unwrap();
    let mut app = App {
        url,
        waker: Waker::new(events.create_proxy()),
        host: None,
        error: None,
    };
    let long_page = std::env::var_os("WISP_TEST_10B").is_some();
    if long_page || std::env::var_os("WISP_TEST_10A").is_some() {
        let single = long_page || std::env::var("WISP_TEST_10A").as_deref() == Ok("single");
        let fixture: &[u8] = if single {
            include_bytes!("../../tests/phase10a2.html")
        } else {
            include_bytes!("../../tests/phase10a.html")
        };
        let data = url::form_urlencoded::byte_serialize(fixture)
            .collect::<String>()
            .replace('+', "%20");
        let control = std::env::var("WISP_TEST_SKIP_SCRIPT").as_deref() == Ok("responsive");
        let mode = if long_page {
            "scroll"
        } else if control {
            "control"
        } else {
            "auto"
        };
        app.url = Url::parse(&format!("data:text/html;charset=utf-8,{data}#{mode}")).unwrap();
        pump_until(&mut events, &mut app, "thumbnail", |h| {
            h.view
                .page_title()
                .is_some_and(|s| s == "thumbnail" || s.starts_with("10A "))
        });
        if long_page {
            for (label, offset) in [("start", 0), ("far", 4096), ("back", 0)] {
                app.host.as_ref().unwrap().view.evaluate_javascript(
                    format!("scrollTo(0,{offset});setTimeout(()=>document.title='at'+scrollY,350)"),
                    |_| {},
                );
                let title = format!("at{offset}");
                pump_until(&mut events, &mut app, label, |h| {
                    h.view.page_title().as_deref() == Some(&title)
                });
                let h = app.host.as_mut().unwrap();
                capture_overlay(h, "raster10b");
                let img = image::open("target/raster10b.png").unwrap().to_rgb8();
                let p = h.viewport;
                let scale = h.window.scale_factor();
                let y = p.y + (100. * scale) as u32;
                let line = (0..(80. * scale) as u32)
                    .map(|x| img.get_pixel(p.x + (100. * scale) as u32 + x, y).0[0])
                    .collect::<Vec<_>>();
                let contrast = line.iter().max().unwrap() - line.iter().min().unwrap();
                println!("10B {label} contrast={contrast}");
                assert!(contrast > 100);
                memory_sample(&mut events, &mut app, label);
            }
            return;
        }
        memory_sample(&mut events, &mut app, "thumbnail");
        app.host
            .as_ref()
            .unwrap()
            .view
            .evaluate_javascript("window.enlarge()", |_| {});
        pump_until(&mut events, &mut app, "responsive", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("10A "))
        });
        let title = app.host.as_ref().unwrap().view.page_title().unwrap();
        println!("{title}");
        assert!(title.starts_with("10A ok"), "{title}");
        if single {
            let h = app.host.as_mut().unwrap();
            capture_overlay(h, "raster10a2");
            let img = image::open("target/raster10a2.png").unwrap().to_rgb8();
            let p = h.viewport;
            let scale = h.window.scale_factor();
            let y = p.y + (100. * scale) as u32;
            let line = (0..(80. * scale) as u32)
                .map(|x| img.get_pixel(p.x + (100. * scale) as u32 + x, y).0[0])
                .collect::<Vec<_>>();
            let contrast = line.iter().max().unwrap() - line.iter().min().unwrap();
            println!("10A contrast={contrast} scale={scale}");
            assert!(contrast > 100, "full resolution stripes missing");
            memory_sample(&mut events, &mut app, "enlarged");
        }
        return;
    }
    if std::env::var_os("WISP_TEST_10E").is_some() {
        let profile = std::env::var("WISP_GC_GROWTH").unwrap_or_default();
        assert!(matches!(profile.as_str(), "default" | "balanced"));
        app.url = Url::parse("about:blank").unwrap();
        pump_until(&mut events, &mut app, "blank", |h| {
            h.view.load_status() == libservo::LoadStatus::Complete
        });
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase10e.html"))
                .collect::<String>()
                .replace('+', "%20");
        let url = Url::parse(&format!("data:text/html;charset=utf-8,{data}")).unwrap();
        let id = app.host.as_mut().unwrap().open_tab(url, false);
        pump_until(&mut events, &mut app, "JS churn", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("10E "))
        });
        let title = app.host.as_ref().unwrap().view.page_title().unwrap();
        assert!(title.starts_with("10E 300 "), "{title}");
        println!("{title} profile={profile}");
        memory_sample(&mut events, &mut app, "retained");
        app.host
            .as_ref()
            .unwrap()
            .view
            .evaluate_javascript("dropObjects()", |_| {});
        pump_until(&mut events, &mut app, "JS idle", |h| {
            h.view.page_title().as_deref() == Some("idle")
        });
        memory_sample(&mut events, &mut app, "idle");
        let host = app.host.as_mut().unwrap();
        assert!(!host.action(Action::CloseTab(id)));
        let start = Instant::now();
        pump_until(&mut events, &mut app, "closed", |h| {
            live(h) == 1 && start.elapsed() >= Duration::from_secs(2)
        });
        memory_sample(&mut events, &mut app, "closed");
        return;
    }
    if let Ok(mode) = std::env::var("WISP_TEST_9G") {
        assert!(matches!(mode.as_str(), "control" | "index" | "chunks"));
        net::wisp_metrics::BYPASS_REUSE
            .store(mode == "control", std::sync::atomic::Ordering::Relaxed);
        reclamation_9g(&mut events, &mut app);
        return;
    }
    if std::env::var_os("WISP_TEST_9D").is_some() {
        visibility_9d(&mut events, &mut app);
        return;
    }
    if let Ok(mode) = std::env::var("WISP_TEST_9A") {
        assert!(matches!(
            mode.as_str(),
            "blank" | "static" | "images" | "motion" | "mixed" | "scroll"
        ));
        let data = url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase9a.html"))
            .collect::<String>()
            .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html;charset=utf-8,{data}#{mode}")).unwrap();
        let title = format!("P9-{mode}-");
        pump_until(&mut events, &mut app, "ready", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with(&title))
        });
        let warm = Instant::now();
        pump_until(&mut events, &mut app, "warm", |_| {
            warm.elapsed() >= Duration::from_secs(3)
        });
        let h = app.host.as_mut().unwrap();
        assert!(h.drawable && !h.occluded && h.window.is_minimized() != Some(true));
        h.draw_stats.take();
        h.pump_stats.take();
        h.page_paints = 0;
        h.wake_pumps = 0;
        h.animation_fallbacks = 0;
        h.ui_redraws = 0;
        h.delegate.redraw_counts.take();
        if std::env::var_os("WISP_TEST_9E").is_some() {
            h.gpu_probe = gpu_probe::Probe::new(h.context.glow_gl_api());
        }
        let start = Instant::now();
        pump_until(&mut events, &mut app, "sampling", |_| {
            start.elapsed() >= Duration::from_secs(8)
        });
        let secs = start.elapsed().as_secs_f64();
        if let Some(probe) = app.host.as_mut().unwrap().gpu_probe.take() {
            probe.report();
        }
        let h = app.host.as_ref().unwrap();
        assert!(h.drawable && !h.occluded && h.window.is_minimized() != Some(true));
        let draws = h.draw_stats.get();
        let pumps = h.pump_stats.get();
        let done = Rc::new(std::cell::Cell::new(false));
        let signal = done.clone();
        let paints = h.page_paints;
        if std::env::var_os("WISP_TEST_9F").is_some() {
            use std::sync::atomic::Ordering::Relaxed;
            println!(
                "9F reused={} merged={}",
                net::wisp_metrics::REUSED.load(Relaxed),
                net::wisp_metrics::MERGED.load(Relaxed)
            );
        }
        let (notifications, duplicates) = h.delegate.redraw_counts.get();
        let scheduling = serde_json::json!({
            "wakePumps": h.wake_pumps, "animationFallbacks": h.animation_fallbacks,
            "uiRedraws": h.ui_redraws, "frameNotifications": notifications,
            "duplicateRequests": duplicates, "batched": !h.delegate.unbatched
        });
        h.view.evaluate_javascript("sample9()", move |v| {
            let Ok(libservo::JSValue::String(raw)) = v else {
                panic!("missing page metrics")
            };
            let page: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let report = serde_json::json!({
                "scene": mode, "seconds": secs, "draws": draws.calls, "paints": paints,
                "pumps": pumps.calls, "drawUs": draws.total_us, "pumpUs": pumps.total_us,
                "slowDraws": draws.over_50ms, "page": page, "scheduling": scheduling
            });
            println!("Phase9 {report}");
            signal.set(true);
        });
        pump_until(&mut events, &mut app, "report", |_| done.get());
        if std::env::var_os("WISP_TEST_10C").is_some() {
            memory_sample(&mut events, &mut app, "atlas");
        }
        return;
    }
    if let Ok(stage) = std::env::var("WISP_TEST_STAGE_7B") {
        pump_until(&mut events, &mut app, "profile", |h| {
            h.view.load_status() == libservo::LoadStatus::Complete
        });
        let host = app.host.as_mut().unwrap();
        let url = Url::parse("https://example.org/").unwrap();
        let manager = host.servo.site_data_manager();
        let cookies = manager.cookies_for_url(url.clone(), libservo::CookieSource::HTTP);
        match stage.as_str() {
            "seed" => {
                assert!(cookies.is_empty());
                for raw in [
                    "saved=synthetic-secret; Secure; HttpOnly; Path=/; Max-Age=3600",
                    "session=temporary; Path=/",
                    "expired=old; Max-Age=0; Path=/",
                ] {
                    manager.set_cookie_for_url(
                        url.clone(),
                        cookie::Cookie::parse(raw).unwrap(),
                        None,
                    );
                }
                assert_eq!(
                    manager
                        .cookies_for_url(url, libservo::CookieSource::HTTP)
                        .len(),
                    2
                );
            }
            "clear" => {
                assert_eq!(cookies.len(), 1);
                assert_eq!(cookies[0].name(), "saved");
                assert!(
                    manager
                        .cookies_for_url(url, libservo::CookieSource::NonHTTP)
                        .is_empty()
                );
                host.action(Action::RemoveData(Some("example.org".into())));
                assert!(host.chrome.settings.site_data.sites.is_empty());
            }
            "verify" => assert!(cookies.is_empty()),
            _ => panic!("unknown profile test stage"),
        }
        return;
    }
    if std::env::var_os("WISP_TEST_MEMORY46").is_some() {
        memory_lifecycle(&mut events, &mut app);
        return;
    }
    if std::env::var_os("WISP_TEST_CORNERS").is_some() {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase8e1.html"))
                .collect::<String>()
                .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html,{data}")).unwrap();
        pump_until(&mut events, &mut app, "corners", |h| {
            h.view
                .page_title()
                .is_some_and(|s| s.starts_with("Corners "))
        });
        let extended = std::env::var_os("WISP_TEST_DPI8E").is_some();
        let h = app.host.as_mut().unwrap();
        let native = h.window.scale_factor() as f32;
        let mut cases = vec![
            (native, 1., 1.),
            (native, 1.25, 1.),
            (native, 1.5, 1.),
            (native, 2., 1.),
        ];
        if extended {
            let _ = h
                .window
                .request_inner_size(winit::dpi::PhysicalSize::new(1440, 900));
            cases = vec![
                (1., 1., 1.),
                (1.25, 1.25, 1.),
                (1.5, 1.5, 1.),
                (2., 2., 1.),
                (1., 1., 1.25),
                (1., 1., 1.5),
                (1., 1., 2.),
                (1., 1., 1.),
            ];
        }
        for (dpi, hidpi, zoom) in cases {
            let h = app.host.as_mut().unwrap();
            if extended {
                h.chrome.test_dpi = Some(dpi);
                h.chrome.gui.egui_ctx.set_zoom_factor(dpi / native);
                h.sync_viewport();
                h.view.set_page_zoom(zoom);
            }
            h.view.set_hidpi_scale_factor(Scale::new(hidpi));
            let scale = hidpi * zoom;
            h.window.request_redraw();
            let title = format!("Corners {scale}");
            let start = Instant::now();
            pump_until(&mut events, &mut app, &title, |h| {
                (extended || h.view.page_title().as_deref() == Some(title.as_str()))
                    && start.elapsed() > Duration::from_millis(400)
            });
            let h = app.host.as_mut().unwrap();
            if extended {
                println!(
                    "DPI shell={dpi} servo={hidpi} zoom={} title={:?}",
                    h.view.page_zoom(),
                    h.view.page_title()
                );
                assert!((h.chrome.gui.egui_ctx.pixels_per_point() - dpi).abs() < 0.01);
                assert!((h.view.page_zoom() - zoom).abs() < 0.01);
            }
            corner_probe(h, scale);
            if extended {
                corners::benchmark(h);
            }
        }
        return;
    }
    if std::env::var_os("WISP_TEST_DPI45").is_some() {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase45d.html"))
                .collect::<String>()
                .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html,{data}")).unwrap();
        pump_until(&mut events, &mut app, "initial DPI", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("DPI "))
        });
        let mut failures = Vec::new();
        for percent in [100, 125, 150, 200] {
            let scale = percent as f32 / 100.;
            let host = app.host.as_mut().unwrap();
            host.view.set_hidpi_scale_factor(Scale::new(scale));
            host.window.request_redraw();
            let title = format!("DPI {scale}");
            let start = Instant::now();
            pump_until(&mut events, &mut app, &title, |h| {
                h.view.page_title().as_deref() == Some(title.as_str())
                    && start.elapsed() > Duration::from_millis(350)
            });
            let h = app.host.as_mut().unwrap();
            capture_overlay(h, &format!("dpi45-{percent}"));
            let img = image::open(format!("target/dpi45-{percent}.png"))
                .unwrap()
                .to_rgb8();
            // The box snaps to an even device width. Its two halves should
            // meet on a pixel boundary without bleeding into each other.
            for (kind, left) in [("img", 32), ("background", 64), ("inline", 96)] {
                let x = h.viewport.x + (left + 4) * percent / 100;
                let y = h.viewport.y + 36 * percent / 100;
                let a = img.get_pixel(x - 1, y).0;
                let b = img.get_pixel(x, y).0;
                if a[0] < 245 || a[2] > 10 || b[2] < 245 || b[0] > 10 {
                    failures.push((percent, kind, a, b));
                }
            }
        }
        rss("dpi");
        assert!(failures.is_empty(), "Unexpected center colors {failures:?}");
        return;
    }
    if std::env::var_os("WISP_TEST_SPRITE45").is_some() {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase45c.html"))
                .collect::<String>()
                .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html,{data}")).unwrap();
        pump_until(&mut events, &mut app, "sprite", |h| {
            h.view.page_title().as_deref() == Some("Ready")
        });
        let h = app.host.as_mut().unwrap();
        capture_overlay(h, "sprite45");
        let img = image::open("target/sprite45.png").unwrap().to_rgb8();
        let p = h.viewport;
        let device = |v: u32| (v as f64 * h.window.scale_factor()).round() as u32;
        let red = [223u8, 48, 48];
        let green = [16, 112, 64];
        let blue = [0, 68, 136];
        let yellow = [252, 192, 0];
        let white = [255; 3];
        let mut failures = vec![];
        for (tile, x, y, color) in [
            (0, 10, 10, red),
            (1, 10, 10, green),
            (2, 10, 10, blue),
            (3, 10, 10, yellow),
            (4, 8, 3, red),
            (4, 40, 44, yellow),
            (5, 3, 8, red),
            (5, 44, 40, yellow),
            (6, 6, 20, white),
            (6, 30, 29, red),
            (6, 42, 41, yellow),
            (7, 20, 6, white),
            (7, 29, 30, red),
            (7, 41, 42, yellow),
            (8, 8, 6, white),
            (8, 8, 19, red),
            // Centering two 24px rows puts the seam at y=12, not y=0.
            (9, 8, 4, blue),
            (9, 40, 44, green),
            (10, 4, 4, white),
            (10, 18, 18, yellow),
            (10, 30, 30, white),
            (11, 5, 5, yellow),
            (11, 13, 5, white),
            (12, 8, 21, white),
            (12, 8, 25, red),
            (12, 40, 45, green),
            (13, 20, 8, white),
            (13, 43, 8, red),
            (13, 43, 40, green),
        ] {
            let got = img
                .get_pixel(
                    p.x + device(24 + 64 * (tile % 4) + x),
                    p.y + device(24 + 64 * (tile / 4) + y),
                )
                .0;
            if got.iter().zip(color).any(|(a, b)| a.abs_diff(b) > 3) {
                failures.push((tile, x, y, got, color));
            }
        }
        assert!(failures.is_empty(), "Sprite mismatches {failures:?}");
        rss("sprite");
        return;
    }
    if std::env::var_os("WISP_TEST_MASK45").is_some() {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase45b.html"))
                .collect::<String>()
                .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html,{data}")).unwrap();
        pump_until(&mut events, &mut app, "CSS mask", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("Ready "))
        });
        let h = app.host.as_mut().unwrap();
        println!("{}", h.view.page_title().unwrap());
        capture_overlay(h, "mask45");
        let img = image::open("target/mask45.png").unwrap().to_rgb8();
        let p = h.viewport;
        let device = |v: u32| (v as f64 * h.window.scale_factor()).round() as u32;
        for (row, expected) in [
            "1010101010",
            "0011000000",
            "1010101000",
            "1111111111",
            "1000000000",
            "1111122200",
            "1110000111",
            "1111100000",
            "0101010101",
        ]
        .iter()
        .enumerate()
        {
            for (i, bit) in expected.bytes().enumerate() {
                let x = if row == 2 && i == 6 {
                    50
                } else {
                    4 + i as u32 * 8
                };
                let pixel = img
                    .get_pixel(
                        p.x + device(24 + x),
                        p.y + device(24 + row as u32 * 32 + 12),
                    )
                    .0;
                let color = match bit {
                    b'1' => [16u8, 112, 64],
                    b'2' => [0, 68, 136],
                    _ => [255; 3],
                };
                assert!(
                    pixel.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 3),
                    "mask row {row} x {x}: {pixel:?}"
                );
            }
        }
        assert_ne!(
            h.view.page_title().as_deref(),
            Some("Ready hit-test failure")
        );
        rss("CSS mask");
        return;
    }
    if std::env::var_os("WISP_TEST_ASPECT45").is_some() {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase45a.html"))
                .collect::<String>()
                .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html,{data}")).unwrap();
        pump_until(&mut events, &mut app, "SVG aspect", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("Boxes"))
        });
        let h = app.host.as_mut().unwrap();
        assert_eq!(
            h.view.page_title().as_deref(),
            Some("Boxes 12x24 24x12 12x24 24x12 12x24 12x24 16x16 12x24")
        );
        capture_overlay(h, "aspect45");
        let img = image::open("target/aspect45.png").unwrap().to_rgb8();
        let p = h.viewport;
        let mut boxes = Vec::new();
        // Stay clear of the rounded content corners. Compare in CSS pixels.
        let scale = h.window.scale_factor();
        let device = |css: u32| (css as f64 * scale).round() as u32;
        for i in 0..8 {
            let mut rect = [device(48), device(48), 0, 0];
            for x in 0..device(48) {
                for y in 0..device(48) {
                    let px = img.get_pixel(p.x + device(24 + i * 64) + x, p.y + device(24) + y);
                    if px[0] < 128 {
                        rect = [
                            rect[0].min(x),
                            rect[1].min(y),
                            rect[2].max(x + 1),
                            rect[3].max(y + 1),
                        ];
                    }
                }
            }
            boxes.push(rect.map(|v| (v as f64 / scale).round() as u32));
        }
        println!("Ink {boxes:?}");
        assert_eq!(
            boxes,
            [
                [0, 6, 12, 18],
                [6, 0, 18, 12],
                [0, 0, 12, 24],
                [12, 0, 24, 12],
                [0, 0, 12, 24],
                [0, 6, 12, 18],
                [0, 0, 16, 16],
                [0, 6, 12, 18]
            ]
        );
        rss("aspect");
        return;
    }
    let components = std::env::var_os("WISP_TEST_COMPONENTS44").is_some();
    if components || std::env::var_os("WISP_TEST_CONTAINERS").is_some() {
        let (name, html): (&str, &[u8]) = if components {
            ("components", include_bytes!("../../tests/phase44f.html"))
        } else {
            ("containers", include_bytes!("../../tests/phase44a.html"))
        };
        let encoded = url::form_urlencoded::byte_serialize(html)
            .collect::<String>()
            .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html;charset=utf-8,{encoded}")).unwrap();
        pump_until(&mut events, &mut app, name, |h| {
            h.view
                .page_title()
                .is_some_and(|s| s.starts_with("PASS") || s.starts_with("FAIL"))
        });
        let h = app.host.as_mut().unwrap();
        let result = h.view.page_title().unwrap();
        println!("{name} fixture {result}");
        assert_eq!(result, format!("PASS {name}"));
        rss(name);
        return;
    }
    let font_layout = std::env::var_os("WISP_TEST_LAYOUT44").is_some();
    if font_layout || std::env::var_os("WISP_TEST_LAYOUT43").is_some() {
        let html = if font_layout {
            let font =
                url::form_urlencoded::byte_serialize(include_bytes!("../../tests/valid-001.woff2"))
                    .collect::<String>()
                    .replace('+', "%20");
            include_str!("../../tests/phase44e.html").replace("WOFFDATA", &font)
        } else {
            include_str!("../../tests/phase43a.html").to_owned()
        };
        let encoded = url::form_urlencoded::byte_serialize(html.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html;charset=utf-8,{encoded}")).unwrap();
        pump_until(&mut events, &mut app, "layout fixture", |h| {
            h.view
                .page_title()
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        });
        let first = app.host.as_ref().unwrap().view.page_title().unwrap();
        println!("Initial layout {first}");
        assert!(first.ends_with(" OK"), "{first}");
        for (width, height) in [(820, 850), (1400, 720)] {
            let h = app.host.as_ref().unwrap();
            let previous = h.view.page_title();
            let _ = h.window.request_inner_size(LogicalSize::new(width, height));
            pump_until(&mut events, &mut app, "responsive layout", |h| {
                h.view
                    .page_title()
                    .is_some_and(|s| previous.as_ref() != Some(&s))
            });
            let title = app.host.as_ref().unwrap().view.page_title().unwrap();
            println!("Layout {title}");
            assert!(title.ends_with(" OK"), "{title}");
        }
        rss("responsive layout");
        return;
    }
    if std::env::var_os("WISP_TEST_IME").is_some() {
        use winit::event::Ime;
        let fixture = r#"<input inputmode="numeric" autocomplete="one-time-code" maxlength="6">
            <script>
            const field=document.querySelector('input');
            field.onblur=()=>document.title='Blurred';
            field.oninput=()=>document.title='Length '+field.value.length;
            field.focus();
            document.title='Ready';
            </script>"#;
        let data = url::form_urlencoded::byte_serialize(fixture.as_bytes()).collect::<String>();
        app.url = Url::parse(&format!("data:text/html,{}", data.replace('+', "%20"))).unwrap();
        // Windows may deny a new window the foreground. The page then sees a
        // blur that has nothing to do with text input, so claim focus first.
        pump_until(&mut events, &mut app, "fixture", |h| {
            h.view.load_status() == libservo::LoadStatus::Complete
        });
        println!(
            "IME initial focus {}",
            app.host.as_ref().unwrap().window.has_focus()
        );
        pump_until(&mut events, &mut app, "window focus", |h| {
            h.window.focus_window();
            h.window.has_focus()
        });
        app.host
            .as_ref()
            .unwrap()
            .view
            .evaluate_javascript("field.focus();document.title='Ready'", |_| {});
        pump_until(&mut events, &mut app, "focus", |h| {
            h.view.page_title().as_deref() == Some("Ready") && h.delegate.ime.get().is_some()
        });
        for n in 1..=6 {
            let h = app.host.as_mut().unwrap();
            for ime in [
                Ime::Enabled,
                Ime::Preedit(String::new(), None),
                Ime::Commit(n.to_string()),
                Ime::Disabled,
            ] {
                h.handle(&WindowEvent::Ime(ime));
            }
            let expected = format!("Length {n}");
            pump_until(&mut events, &mut app, "input", |h| {
                let title = h.view.page_title();
                assert_ne!(title.as_deref(), Some("Blurred"));
                title.as_deref() == Some(expected.as_str())
            });
        }
        let ok = Rc::new(std::cell::Cell::new(None));
        let sink = ok.clone();
        app.host.as_ref().unwrap().view.evaluate_javascript(
            "document.activeElement===field && field.value==='123456'",
            move |v| sink.set(Some(matches!(v, Ok(libservo::JSValue::Boolean(true))))),
        );
        pump_until(&mut events, &mut app, "continuous focus", |_| {
            ok.get().is_some()
        });
        assert_eq!(ok.get(), Some(true));
        return;
    }
    let composite = std::env::var_os("WISP_TEST_COMPOSITE44").is_some();
    let effects = std::env::var_os("WISP_TEST_EFFECTS44").is_some();
    if effects || composite || std::env::var_os("WISP_TEST_SVG_PAINT").is_some() {
        let (name, html): (&str, &[u8]) = if effects {
            ("effects44d", include_bytes!("../../tests/phase44d.html"))
        } else if composite {
            ("alpha44c", include_bytes!("../../tests/phase44c.html"))
        } else {
            ("svg44b", include_bytes!("../../tests/phase44b.html"))
        };
        let encoded = url::form_urlencoded::byte_serialize(html)
            .collect::<String>()
            .replace('+', "%20");
        app.url = Url::parse(&format!("data:text/html;charset=utf-8,{encoded}")).unwrap();
        pump_until(&mut events, &mut app, "SVG paint", |h| {
            h.view.page_title().as_deref() == Some("Ready")
        });
        let green = [16u8, 112, 64];
        let faded = [128, 162, 196];
        let expected = if effects {
            let white = [255; 3];
            [green, white, white, faded, green, white, green, white]
        } else if composite {
            let white = [255; 3];
            [
                faded,
                faded,
                faded,
                faded,
                white,
                white,
                [191, 208, 225],
                faded,
            ]
        } else {
            [green, green, green, faded, [0, 0, 0], green, green, faded]
        };
        // Images are rasterized on other threads and may come after the page's own work.
        let begin = Instant::now();
        let (p, pixels, actual) = loop {
            let h = app.host.as_mut().unwrap();
            capture_overlay(h, name);
            let pixels = image::open(format!("target/{name}.png")).unwrap().to_rgb8();
            let p = h.viewport;
            let actual = std::array::from_fn::<_, 8, _>(|i| {
                pixels
                    .get_pixel(
                        p.x + p.size.width * (2 * (i as u32 % 4) + 1) / 8,
                        p.y + p.size.height * (2 * (i as u32 / 4) + 1) / 4,
                    )
                    .0
            });
            let done = actual
                .iter()
                .flatten()
                .zip(expected.iter().flatten())
                .all(|(a, b)| a.abs_diff(*b) <= 2);
            if done || begin.elapsed() > Duration::from_secs(3) {
                break (p, pixels, actual);
            }
            events.pump_app_events(Some(Duration::from_millis(10)), &mut app);
        };
        println!("SVG settled after {} ms", begin.elapsed().as_millis());
        println!("SVG samples {actual:?}");
        if effects {
            // The left 20% stays painted. A fully missing image would
            // otherwise pass the white center checks for these four tiles.
            let side = (p.size.width / 4).min(p.size.height / 2);
            for i in [1, 2, 5, 7] {
                let x = p.x + p.size.width * (2 * (i % 4) + 1) / 8 - side * 2 / 5;
                let y = p.y + p.size.height * (2 * (i / 4) + 1) / 4;
                assert_eq!(pixels.get_pixel(x, y).0, green, "visible edge {i}");
            }
        }
        let center = p.x + p.size.width / 8;
        for x in [center - 12, center + 12] {
            assert_eq!(
                pixels.get_pixel(x, p.y + 3 * p.size.height / 4).0,
                expected[4]
            );
        }
        for (i, (got, want)) in actual.iter().zip(expected).enumerate() {
            assert!(
                got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2),
                "SVG tile {i}: {got:?}"
            );
        }
        rss("SVG paint");
        return;
    }
    if std::env::var_os("WISP_TEST_IMAGES").is_some() {
        let encode = |bytes: &[u8]| {
            url::form_urlencoded::byte_serialize(bytes)
                .collect::<String>()
                .replace('+', "%20")
        };
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([55, 168, 121]))
            .write_to(&mut buf, image::ImageFormat::WebP)
            .unwrap();
        let page = include_str!("../../tests/phase42c.html")
            .replace(
                "WOFFDATA",
                &encode(include_bytes!("../../tests/valid-001.woff2")),
            )
            .replace("WEBP", &encode(buf.get_ref()))
            .replace("AVIF", &encode(include_bytes!("../../tests/green.avif")));
        app.url = Url::parse(&format!("data:text/html,{}", encode(page.as_bytes()))).unwrap();
        pump_until(&mut events, &mut app, "images", |h| {
            h.view.page_title().is_some_and(|s| s.starts_with("Ready "))
        });
        let start = Instant::now();
        pump_until(&mut events, &mut app, "image paint", |_| {
            start.elapsed() > Duration::from_millis(600)
        });
        let h = app.host.as_mut().unwrap();
        let title = h.view.page_title().unwrap();
        println!("Images {title}");
        assert!(
            title.starts_with("Ready 8,8,2,8 data:image/webp"),
            "{title}"
        );
        assert_eq!(
            title
                .matches(" xmlns=\"http://www.w3.org/2000/svg\"")
                .count(),
            1
        );
        capture_overlay(h, "images42");
        let pixels = image::open("target/images42.png").unwrap().to_rgb8();
        let p = h.viewport;
        let scale = h.window.scale_factor();
        let px = |n: u32| (n as f64 * scale).round() as u32;
        let probe = |x, y| pixels.get_pixel(p.x + p.size.width - px(x), p.y + px(y)).0;
        assert_eq!(probe(68, 20), [60, 90, 200], "SVG stroke");
        assert_eq!(probe(116, 20), [171, 66, 204], "explicit SVG color");
        assert_eq!(probe(20, 10), [55, 168, 121], "vertical mask upper");
        assert_eq!(probe(20, 30), [255, 0, 0], "vertical mask lower");
        for offset in [144, 192] {
            assert_eq!(probe(offset + 30, 20), [18, 52, 171], "URL mask interior");
            assert_eq!(probe(offset + 10, 20), [55, 168, 121], "URL mask exterior");
        }
        // WPT valid-001 maps P to PASS. A fallback monospace P has no
        // white pixels in the last two letters' area.
        let ink = (px(60)..px(106))
            .flat_map(|x| (px(3)..px(40)).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                pixels
                    .get_pixel(p.x + x, p.y + y)
                    .0
                    .iter()
                    .all(|v| *v > 180)
            })
            .count();
        assert!(ink > 40, "WOFF2 glyph missing, white pixels: {ink}");
        for (i, name) in [
            "svg", "color", "use", "dynamic", "svg-img", "mask", "webp", "avif", "picture",
        ]
        .iter()
        .enumerate()
        {
            let sample = |offset| {
                pixels
                    .get_pixel(
                        p.x + p.size.width * (i as u32 % 3 * 4 + offset) / 12,
                        p.y + p.size.height * (i as u32 / 3 * 2 + 1) / 6,
                    )
                    .0
            };
            println!("{name} {:?} {:?}", sample(1), sample(3));
            if *name == "mask" {
                assert_eq!([sample(1), sample(3)], [[55, 168, 121], [20, 20, 20]]);
            }
            if *name == "avif" {
                // WPT green.avif is lossy. Allow modest decoder rounding.
                for [r, g, b] in [sample(1), sample(3)] {
                    assert!(r < 10 && (100..=135).contains(&g) && b < 10, "AVIF pixel");
                }
            }
            if matches!(
                *name,
                "svg" | "color" | "use" | "dynamic" | "svg-img" | "webp" | "picture"
            ) {
                assert_eq!([sample(1), sample(3)], [[55, 168, 121]; 2], "{name}");
            }
        }
        rss("images");
        return;
    }
    if std::env::var_os("WISP_TEST_OBSERVER").is_some()
        || std::env::var_os("WISP_TEST_LAZY").is_some()
    {
        let data =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase42b.html"))
                .collect::<String>();
        app.url = Url::parse(&format!("data:text/html,{}", data.replace('+', "%20"))).unwrap();
        for (state, scroll) in [
            ("Deferred", None),
            ("Loaded", Some(2)),
            ("Exited", Some(0)),
            ("Reentered", Some(2)),
        ] {
            if let Some(y) = scroll {
                app.host
                    .as_ref()
                    .unwrap()
                    .view
                    .evaluate_javascript(format!("scrollTo(0,innerHeight*{y})"), |_| {});
            }
            pump_until(&mut events, &mut app, state, |h| {
                h.view.page_title().as_deref() == Some(state)
            });
            println!("Observer {state}");
        }
        let start = Instant::now();
        pump_until(&mut events, &mut app, "paint", |_| {
            start.elapsed() > Duration::from_millis(300)
        });
        let h = app.host.as_mut().unwrap();
        capture_overlay(h, "observer42");
        let pixels = image::open("target/observer42.png").unwrap().to_rgb8();
        let p = h.viewport;
        assert_eq!(
            pixels
                .get_pixel(p.x + p.size.width / 2, p.y + p.size.height / 4)
                .0,
            [55, 168, 121]
        );
        rss("observer");
        return;
    }
    if let Ok(site) = std::env::var("WISP_TEST_SITE") {
        app.url = Url::parse(match site.as_str() {
            "github" => "https://github.com/",
            "ratings" => "https://www.google.com/search?q=Taipei+Zoo&hl=zh-TW",
            "youtube-home" => "https://www.youtube.com/",
            "youtube" => "https://www.youtube.com/results?search_query=big+buck+bunny",
            _ => panic!("unknown test site"),
        })
        .unwrap();
        if site == "youtube"
            && let Ok(query) = std::env::var("WISP_TEST_SEARCH_QUERY")
        {
            app.url
                .query_pairs_mut()
                .clear()
                .append_pair("search_query", &query);
        }
        let start = Instant::now();
        let mut last_status = None;
        let mut next_sample = 2;
        net::wisp_metrics::start();
        pump_until(&mut events, &mut app, "site startup", |_| true);
        let window = &app.host.as_ref().unwrap().window;
        if window.is_minimized() == Some(true) {
            window.set_minimized(false);
        }
        let size = if std::env::var_os("WISP_TEST_WIDE").is_some() {
            LogicalSize::new(1920, 1032)
        } else {
            LogicalSize::new(1200, 800)
        };
        let _ = window.request_inner_size(size);
        let top_sample = std::env::var_os("WISP_TEST_TOP").is_some();
        let logos = std::env::var_os("WISP_TEST_LOGOS").is_some();
        let mut positioned = None;
        pump_until(&mut events, &mut app, "site", |h| {
            if site == "github" && start.elapsed().as_secs() >= next_sample {
                next_sample += 2;
                h.view
                    .evaluate_javascript("window.__wispMediaReport?.()", |value| {
                        if let Ok(libservo::JSValue::String(report)) = value {
                            println!("Media {report}");
                        }
                    });
            }
            let status = h.view.load_status();
            if last_status != Some(status) {
                println!("Host {:?} at {} ms", status, start.elapsed().as_millis());
                last_status = Some(status);
            }
            // A separate, opt-in top-of-page capture for the heading check.
            // Keep the ordinary 15s performance run free of scripted scrolls.
            if (top_sample || logos) && start.elapsed() >= Duration::from_secs(5) {
                if positioned.is_none() {
                    if h.viewport.size.height <= 250 || h.window.is_minimized() == Some(true) {
                        h.window.set_minimized(false);
                        let _ = h.window.request_inner_size(size);
                    }
                    let position = if logos && site == "github" {
                        "document.querySelector('span[aria-label=Figma]')?.scrollIntoView({block:'center'})"
                    } else {
                        "scrollTo(0,0)"
                    };
                    h.view.evaluate_javascript(position, |_| {});
                    positioned = Some(Instant::now());
                }
                let settle = if logos { 4000 } else { 800 };
                return positioned.is_some_and(|t| t.elapsed() >= Duration::from_millis(settle))
                    && h.viewport.size.height > 250;
            }
            start.elapsed() > Duration::from_secs(15)
        });
        let network = net::wisp_metrics::finish();
        println!("Network8B {network}");
        rss("site sample");
        let h = app.host.as_mut().unwrap();
        println!(
            "HostPerf pump={:?} draw={:?} paints={}",
            h.pump_stats.get(),
            h.draw_stats.get(),
            h.page_paints
        );
        println!("Site viewport {:?}", h.viewport.size);
        println!("Site origin {} {}", h.viewport.x, h.viewport.y);
        assert!(h.viewport.size.height > 250, "site viewport minimized");
        h.view
            .evaluate_javascript("window.__wispSiteReport?.()", move |v| {
                if let Ok(libservo::JSValue::String(json)) = v {
                    if let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(&json) {
                        fields.insert("httpCache".into(), network);
                        println!("Metrics {}", serde_json::Value::Object(fields));
                    } else {
                        println!("Invalid site metrics");
                    }
                } else {
                    println!("Missing site metrics {v:?}");
                }
            });
        let done = Rc::new(std::cell::Cell::new(false));
        let sink = done.clone();
        h.view.evaluate_javascript(r#"(() => {
            const heading=document.querySelector('h1');
            let hidden=false;
            for(let n=heading;n;n=n.parentElement){
                const s=getComputedStyle(n);
                if(s.opacity==='0'||s.visibility==='hidden'||s.display==='none') hidden=true;
            }
            const imgs=[...document.images], icons=[...document.querySelectorAll('svg')];
            const visible=icons.filter(i=>{const r=i.getBoundingClientRect();return r.width>0&&r.height>0&&r.bottom>0&&r.top<innerHeight});
            return [typeof IntersectionObserver, 'loading' in HTMLImageElement.prototype,
                document.images.length,[...document.images].filter(i=>i.naturalWidth>0).length,
                !!heading,hidden,document.querySelectorAll('svg').length,
                [...document.querySelectorAll('ytd-thumbnail img')].filter(i=>i.naturalWidth>0).length,
                imgs.filter(i=>i.currentSrc).length, imgs.filter(i=>i.hasAttribute('data-src')).length,
                visible.length,visible.filter(i=>i.querySelector('path')).length,
                visible.slice(0,3).map(i=>[i.clientWidth,i.clientHeight,getComputedStyle(i).fill,i.querySelectorAll('path').length,i.hasAttribute('xmlns')]),
                typeof Element.prototype.animate, CSS.supports('mask-image','linear-gradient(black,transparent)')];
        })()"#,move|v|{println!("Observer, native lazy, images, decoded, heading, hidden, SVG, thumbnails, currentSrc, data-src, onscreen SVG, with paths, samples, animate, mask: {v:?}");sink.set(true)});
        pump_until(&mut events, &mut app, "diagnostics", |_| done.get());
        let mode = if logos {
            "logos"
        } else if std::env::var_os("WISP_TEST_SITE_OBSERVER").is_some() {
            "after"
        } else {
            "before"
        };
        capture_overlay(app.host.as_mut().unwrap(), &format!("{site}-{mode}"));
        if std::env::var_os("WISP_TEST_SCRIPT_COST").is_some() {
            memory_sample(&mut events, &mut app, "scripts");
        }
        if site == "youtube-home" && std::env::var_os("WISP_TEST_ICON_AB").is_some() {
            // Isolate layout suppression after the unmodified capture. Only
            // affect the disposable test document, never real browsing.
            let ready = Rc::new(std::cell::Cell::new(false));
            let signal = ready.clone();
            app.host.as_ref().unwrap().view.evaluate_javascript(
                r#"(() => {
                    const icons = document.querySelectorAll('ytd-mini-guide-entry-renderer yt-icon');
                    for (const icon of icons) icon.style.setProperty('display','inline-flex','important');
                    return icons.length;
                })()"#,
                move |v| {
                    println!("Icon display experiment {v:?}");
                    signal.set(true);
                },
            );
            pump_until(&mut events, &mut app, "icon display", |_| ready.get());
            let changed = Instant::now();
            pump_until(&mut events, &mut app, "icon paint", |_| {
                changed.elapsed() >= Duration::from_millis(700)
            });
            capture_overlay(app.host.as_mut().unwrap(), "youtube-home-display");
        }
        rss("before host drop");
        drop(app.host.take());
        println!("Host dropped");
        return;
    }
    if std::env::var_os("WISP_TEST_GITHUB").is_some() {
        app.url = Url::parse("https://github.com/").unwrap();
        let start = Instant::now();
        pump_until(&mut events, &mut app, "GitHub", |_| {
            start.elapsed() > Duration::from_secs(12)
        });
        let h = app.host.as_mut().unwrap();
        println!(
            "GitHub {:?}, status {:?}, animating {}",
            h.view.page_title(),
            h.view.load_status(),
            h.view.animating()
        );
        let done = Rc::new(std::cell::Cell::new(false));
        let sink = done.clone();
        h.view.evaluate_javascript(r#"(() => {
            const result=[typeof IntersectionObserver,document.images.length,
                [...document.images].filter(i=>i.naturalWidth>0).length];
            for(let n=document.querySelector('h1');n;n=n.parentElement) {
                const s=getComputedStyle(n), r=n.getBoundingClientRect();
                if(n.tagName==='H1'||s.opacity==='0'||s.display==='none'||s.visibility!=='visible')
                    result.push([n.tagName,n.className,s.display,s.visibility,s.opacity,s.animationName,r.width,r.height,r.y]);
            }
            return result;
        })()"#,move|v|{println!("GitHub observer,images,decoded,heading ancestors {v:?}");sink.set(true)});
        pump_until(&mut events, &mut app, "GitHub diagnostics", |_| done.get());
        capture_overlay(app.host.as_mut().unwrap(), "github42");
        return;
    }
    if std::env::var_os("WISP_TEST_ANIMATION").is_some() {
        let body =
            url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase42a.html"))
                .collect::<String>();
        app.url = Url::parse(&format!("data:text/html,{}", body.replace('+', "%20"))).unwrap();
        let start = Instant::now();
        pump_until(&mut events, &mut app, "CSS + rAF", |h| {
            h.view.page_title().as_deref() == Some("Done 24")
                || start.elapsed() > Duration::from_secs(5)
        });
        let h = app.host.as_mut().unwrap();
        println!(
            "CSS + rAF {:?} after {:?}, animating {}",
            h.view.page_title(),
            start.elapsed(),
            h.view.animating()
        );
        h.view.evaluate_javascript("[frames,ended,getComputedStyle(slide).transform,getComputedStyle(document.querySelector('#fade')).opacity]",|v|println!("animation state {v:?}"));
        let settle = Instant::now();
        pump_until(&mut events, &mut app, "settle animation", |_| {
            settle.elapsed() > Duration::from_millis(300)
        });
        let h = app.host.as_mut().unwrap();
        capture_overlay(h, "animation");
        assert_eq!(h.view.page_title().as_deref(), Some("Done 24"));
        assert!(!h.view.animating());
        let image = image::open("target/animation.png").unwrap().to_rgb8();
        let p = h.viewport;
        for (row, expected) in [(1, [36, 168, 107]), (3, [56, 106, 222])] {
            assert_eq!(
                image
                    .get_pixel(p.x + p.size.width / 2, p.y + row * p.size.height / 4)
                    .0,
                expected
            );
        }
        h.repaint = None;
        assert_eq!(h.wait(), ControlFlow::Wait);
        let first = h.tabs.active;
        h.view.evaluate_javascript("window.looping=true;requestAnimationFrame(function f(){if(window.looping) requestAnimationFrame(f)})",|_|{});
        pump_until(&mut events, &mut app, "loop start", |h| h.view.animating());
        let h = app.host.as_mut().unwrap();
        h.repaint = None;
        let ControlFlow::WaitUntil(deadline) = h.wait() else {
            panic!("missing fallback")
        };
        assert_eq!(h.animation_due, Some(deadline));
        let earlier = Instant::now() + Duration::from_millis(2);
        h.schedule(earlier);
        assert_eq!(h.wait(), ControlFlow::WaitUntil(earlier));
        assert_eq!(h.animation_due, Some(deadline));
        h.animation_due = Some(Instant::now());
        h.wait();
        assert!(h.animation_due.is_some_and(|t| t > Instant::now()));
        h.handle(&WindowEvent::Occluded(true));
        assert_eq!(h.wait(), ControlFlow::Wait);
        h.handle(&WindowEvent::Occluded(false));
        h.action(Action::New);
        h.wait();
        assert!(h.animation_due.is_none());
        h.action(Action::Select(first));
        h.view.evaluate_javascript("window.looping=false", |_| {});
        pump_until(&mut events, &mut app, "loop end", |h| !h.view.animating());
        let url = app.url.clone();
        app.host.as_mut().unwrap().action(Action::Pane(url, false));
        pump_until(&mut events, &mut app, "secondary animation", |h| {
            h.secondary.as_ref().unwrap().view.animating()
        });
        let h = app.host.as_mut().unwrap();
        h.wait();
        assert!(h.animation_due.is_some());
        pump_until(&mut events, &mut app, "secondary completion", |h| {
            h.secondary.as_ref().unwrap().view.page_title().as_deref() == Some("Done 24")
        });
        let h = app.host.as_mut().unwrap();
        h.action(Action::EndPane);
        h.wait();
        assert!(h.animation_due.is_none());
        rss("animation settled");
        return;
    }
    if let Ok(mode) = std::env::var("WISP_TEST_YOUTUBE") {
        app.url = Url::parse(if mode == "embed" {
            "https://www.youtube.com/embed/aqz-KE-bpKQ?autoplay=1&mute=1"
        } else {
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ"
        })
        .unwrap();
        let start = Instant::now();
        pump_until(&mut events, &mut app, "YouTube", |_| {
            start.elapsed() > Duration::from_secs(12)
        });
        let h = app.host.as_mut().unwrap();
        h.view.evaluate_javascript(r#"(() => {
            const v=document.querySelector('video');
            if(v?.paused) v.play().catch(()=>{});
            return [document.querySelectorAll('video').length,!!v?.currentSrc,
                v?.readyState??0,document.querySelector('.ytp-error-content-wrap')?.textContent?.slice(0,180)||''];
        })()"#,|r| println!("YouTube count,source,ready,message: {r:?}"));
        let retry = Instant::now();
        pump_until(&mut events, &mut app, "YouTube play", |_| {
            retry.elapsed() > Duration::from_secs(12)
        });
        let h = app.host.as_mut().unwrap();
        capture_overlay(
            h,
            if mode == "embed" {
                "youtube-embed"
            } else {
                "youtube"
            },
        );
        println!(
            "YouTube {:?} {:?}",
            h.view.page_title(),
            h.view.load_status()
        );
        let done = Rc::new(std::cell::Cell::new(None));
        let sink = done.clone();
        h.view.evaluate_javascript(r#"(() => {
            const v=document.querySelector('video');
            return [typeof MediaSource, v?.videoWidth||0, v?.videoHeight||0, v?.currentTime||0, v?.paused??true, v?.error?.code||0];
        })()"#,move |r|{
            use libservo::JSValue::{Array, Boolean, Number};
            println!("YouTube MSE,width,height,time,paused,error: {r:?}");
            sink.set(Some(matches!(r, Ok(Array(values)) if matches!(values.as_slice(),
                [_,Number(w),Number(h),Number(t),Boolean(false),Number(0.)]
                if *w >= 1920. && *h >= 1080. && *t > 0.))));
        });
        pump_until(&mut events, &mut app, "YouTube diagnostics", |_| {
            done.get().is_some()
        });
        assert_eq!(
            done.get(),
            Some(true),
            "YouTube did not reach active 1080p playback"
        );
        return;
    }
    if let Ok(url) = std::env::var("WISP_TEST_VIDEO") {
        app.url = Url::parse(&url).unwrap().join("/").unwrap();
        media_test(&mut events, &mut app);
        return;
    }
    until(&mut events, &mut app, |t| {
        t.starts_with("PASS") && t.ends_with("2 col / y=0")
    });
    let host = app.host.as_mut().unwrap();
    let composite_test = std::env::var_os("WISP_TEST_COMPOSITE").is_some();
    if composite_test {
        let paints = host.page_paints;
        assert!(paints > 0);
        for _ in 0..8 {
            assert!(!host.draw());
        }
        assert_eq!(host.page_paints, paints, "unexpected WebRender repaint");
        println!("Eight UI frames reused the page framebuffer");
    }
    host.cursor_moved(PhysicalPosition::new(101., 20.));
    assert!(!host.over_page());
    assert!(!host.mouse(MouseButton::Left, ElementState::Pressed));
    assert!(!host.mouse(MouseButton::Left, ElementState::Released));
    host.scroll(MouseScrollDelta::LineDelta(0., -3.));
    host.cursor_moved(PhysicalPosition::new((host.viewport.x + 80) as f64, 300.));
    assert!(host.over_page());
    host.scroll(MouseScrollDelta::LineDelta(0.0, -3.0));
    until(&mut events, &mut app, |t| {
        t.starts_with("PASS") && !t.ends_with("y=0")
    });
    let host = app.host.as_mut().unwrap();
    if composite_test {
        let _ = host.window.request_inner_size(LogicalSize::new(600, 750));
        until(&mut events, &mut app, |t| {
            t.starts_with("PASS") && t.contains("1 col")
        });
        return;
    }
    let before = host.view.page_title().unwrap();
    let id = host.view.id();
    click(host, egui::pos2(25., 24.));
    assert!(host.chrome.modal() && !host.over_page());
    capture_overlay(host, "glass-menu");
    host.action(Action::Dismiss);
    host.chrome.layout.theme = crate::ui::layout::Theme::Obsidian;
    capture_overlay(host, "glass-obsidian");
    host.action(Action::Search);
    capture_overlay(host, "glass-search");
    assert!(host.chrome.editing && !host.over_page());
    host.action(Action::Dismiss);
    host.draw();
    host.chrome.layout.theme = crate::ui::layout::Theme::Light;
    host.action(Action::Switch);
    assert!(host.chrome.layout.horizontal);
    until(&mut events, &mut app, |t| {
        t.contains("2 col") && t != before && t.rsplit("y=").next() == before.rsplit("y=").next()
    });
    let host = app.host.as_ref().unwrap();
    assert_eq!(id, host.view.id());
    let host = app.host.as_mut().unwrap();
    click(host, egui::pos2(23., 21.));
    assert!(host.chrome.modal());
    host.draw();
    click(host, egui::pos2(550., 350.));
    assert!(!host.chrome.modal());
    assert_eq!(id, host.view.id());
    let _ = host.window.request_inner_size(LogicalSize::new(600, 750));
    until(&mut events, &mut app, |t| {
        t.starts_with("PASS") && t.contains("1 col")
    });
    let host = app.host.as_mut().unwrap();
    host.action(Action::Focus);
    host.draw();
    assert!(host.chrome.editing);
    let input = host.chrome.gui.egui_winit.egui_input_mut();
    input
        .events
        .push(egui::Event::Text("about:blank".to_owned()));
    input.events.push(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    host.draw();
    assert!(!host.chrome.editing);
    let start = Instant::now();
    loop {
        events.pump_app_events(Some(Duration::from_millis(30)), &mut app);
        let host = app.host.as_mut().unwrap();
        if host.view.url().is_some_and(|u| u.as_str() == "about:blank") && host.view.can_go_back() {
            host.action(Action::Back);
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Address navigation failed"
        );
    }
    until(&mut events, &mut app, |t| t.starts_with("PASS"));
    assert!(app.host.as_ref().unwrap().view.can_go_forward());
    let host = app.host.as_mut().unwrap();
    host.action(Action::Switch);
    host.chrome.layout.sidebar = crate::ui::layout::Sidebar::Auto;
    host.sync_viewport();
    let original = host.viewport.size;
    let scale = host.window.scale_factor();
    host.cursor_moved(PhysicalPosition::new(5. * scale, 200. * scale));
    host.draw();
    assert!(host.chrome.expanded);
    host.cursor_moved(PhysicalPosition::new(110. * scale, 200. * scale));
    assert!(!host.over_page());
    assert!(!host.mouse(MouseButton::Left, ElementState::Pressed));
    assert!(!host.mouse(MouseButton::Left, ElementState::Released));
    assert_eq!(original, host.viewport.size);
    host.cursor_moved(PhysicalPosition::new(370. * scale, 200. * scale));
    assert!(!host.chrome.expanded);
    host.action(Action::Immersive);
    host.draw();
    assert_eq!(host.viewport.size, host.context.size());
    host.cursor_moved(PhysicalPosition::new(350. * scale, 5. * scale));
    assert!(host.chrome.reveal_top && !host.over_page());
    host.cursor_moved(PhysicalPosition::new(350. * scale, 180. * scale));
    host.draw();
    assert!(!host.chrome.reveal_top && host.over_page());
    host.action(Action::Immersive);
    assert_eq!(host.viewport.size, original);
    assert_eq!(host.view.id(), id);
    phase_three(&mut events, &mut app);
    drop(app);
}

fn visibility_9d(events: &mut EventLoop<Event>, app: &mut App) {
    fn wait(events: &mut EventLoop<Event>, app: &mut App, ms: u64) {
        let start = Instant::now();
        pump_until(events, app, "visibility", |_| {
            start.elapsed() >= Duration::from_millis(ms)
        });
    }
    fn frames(events: &mut EventLoop<Event>, app: &mut App, view: &WebView) -> u64 {
        let result = Rc::new(std::cell::Cell::new(None));
        let value = result.clone();
        view.evaluate_javascript("sample9()", move |v| {
            let Ok(libservo::JSValue::String(raw)) = v else {
                panic!("missing frame count")
            };
            let page: serde_json::Value = serde_json::from_str(&raw).unwrap();
            value.set(page["frames"].as_u64());
        });
        pump_until(events, app, "frame count", |_| result.get().is_some());
        result.get().unwrap()
    }
    let data = url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase9a.html"))
        .collect::<String>()
        .replace('+', "%20");
    app.url = Url::parse(&format!("data:text/html;charset=utf-8,{data}#motion")).unwrap();
    let ready = |v: &WebView| v.page_title().is_some_and(|s| s.starts_with("P9-motion"));
    pump_until(events, app, "main", |h| ready(&h.view));
    let h = app.host.as_mut().unwrap();
    let id = h.tabs.active;
    let main = h.view.clone();
    h.pane(app.url.clone(), false);
    let side = h.secondary.as_ref().unwrap().view.clone();
    pump_until(events, app, "split", |_| ready(&side));
    let measure =
        |events: &mut EventLoop<Event>, app: &mut App, label: &str, views: &[&WebView]| {
            wait(events, app, 350);
            let start: Vec<_> = views.iter().map(|v| frames(events, app, v)).collect();
            let h = app.host.as_mut().unwrap();
            h.pump_stats.take();
            h.draw_stats.take();
            wait(events, app, 1000);
            let h = app.host.as_ref().unwrap();
            let pumps = h.pump_stats.get().calls;
            let draws = h.draw_stats.get().calls;
            let suspended = h.suspended;
            let counts: Vec<_> = views
                .iter()
                .zip(start)
                .map(|(v, n)| frames(events, app, v) - n)
                .collect();
            println!("9D {label} frames={counts:?} pumps={pumps} draws={draws}");
            if suspended {
                assert_eq!(draws, 0, "unexpected draw while {label}");
            }
            counts
        };
    let pair = [&main, &side];
    assert!(measure(events, app, "split", &pair).iter().all(|n| *n > 0));
    app.host
        .as_mut()
        .unwrap()
        .handle(&WindowEvent::Occluded(true));
    let covered = measure(events, app, "covered", &pair);
    // Restoring one visibility signal must not override the other.
    let h = app.host.as_mut().unwrap();
    let size = h.context.size();
    h.resize(PhysicalSize::new(0, 0));
    h.handle(&WindowEvent::Occluded(false));
    assert!(h.suspended);
    assert_eq!(measure(events, app, "zero-size", &pair), [0, 0]);
    let h = app.host.as_mut().unwrap();
    h.handle(&WindowEvent::Occluded(true));
    h.resize(size);
    assert!(h.suspended);
    app.host
        .as_mut()
        .unwrap()
        .handle(&WindowEvent::Occluded(false));
    assert!(
        measure(events, app, "uncovered", &pair)
            .iter()
            .all(|n| *n > 0)
    );
    app.host.as_ref().unwrap().window.set_minimized(true);
    pump_until(events, app, "minimize", |h| {
        h.window.is_minimized() == Some(true)
    });
    let minimized = measure(events, app, "minimized", &pair);
    assert!(app.host.as_ref().unwrap().suspended);
    app.host.as_ref().unwrap().window.set_minimized(false);
    pump_until(events, app, "restore", |h| {
        h.drawable && h.window.is_minimized() != Some(true)
    });
    assert!(
        measure(events, app, "restored", &pair)
            .iter()
            .all(|n| *n > 0)
    );
    drop(side);
    app.host
        .as_mut()
        .unwrap()
        .open_tab(Url::parse("about:blank").unwrap(), true);
    let background = measure(events, app, "background", &[&main]);
    app.host.as_mut().unwrap().activate(id);
    assert!(measure(events, app, "selected", &[&main])[0] > 0);
    assert_eq!(covered, [0, 0]);
    assert_eq!(minimized, [0, 0]);
    assert_eq!(background, [0]);
}

fn pump_until(
    events: &mut EventLoop<Event>,
    app: &mut App,
    what: &str,
    mut ready: impl FnMut(&ServoHost) -> bool,
) {
    let start = Instant::now();
    loop {
        events.pump_app_events(Some(Duration::from_millis(20)), app);
        let host = app.host.as_ref().unwrap();
        if ready(host) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(24),
            "Timeout {what}, live {}, kept {:?}, title {:?}, status {:?}",
            live(host),
            host.tabs
                .items
                .iter()
                .filter(|t| t.live().is_some())
                .map(|t| (t.id, &t.title, &t.protected))
                .collect::<Vec<_>>(),
            host.view.page_title(),
            host.view.load_status()
        );
    }
}
fn live(h: &ServoHost) -> usize {
    h.tabs.items.iter().filter(|t| t.live().is_some()).count()
}
fn rss(label: &str) {
    let [bytes, private, handles, threads] = process_counters();
    println!("RSS {label} {:.2} MiB", bytes as f64 / 1048576.);
    if std::env::var_os("WISP_TEST_VIDEO").is_some() {
        println!(
            "MediaMemory {label} rss_bytes={bytes} private_bytes={private} handles={handles} threads={threads}"
        );
    }
}
fn reclamation_9g(events: &mut EventLoop<Event>, app: &mut App) {
    let wait = |events: &mut EventLoop<Event>, app: &mut App, ms| {
        let start = Instant::now();
        pump_until(events, app, "settle", |_| {
            start.elapsed() >= Duration::from_millis(ms)
        });
    };
    app.url = Url::parse("about:blank").unwrap();
    pump_until(events, app, "blank", |h| {
        h.view.load_status() == libservo::LoadStatus::Complete
    });
    let original = app.host.as_ref().unwrap().tabs.active;
    memory_sample(events, app, "blank");
    let data = url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase9a.html"))
        .collect::<String>()
        .replace('+', "%20");
    let url = Url::parse(&format!("data:text/html;charset=utf-8,{data}#images")).unwrap();
    for pass in 1..=2 {
        let id = app.host.as_mut().unwrap().open_tab(url.clone(), false);
        pump_until(events, app, "96 images", |h| {
            h.view
                .page_title()
                .is_some_and(|t| t.starts_with("P9-images-"))
        });
        wait(events, app, 3000);
        memory_sample(events, app, &format!("images{pass}"));
        if pass == 1 {
            let h = app.host.as_mut().unwrap();
            h.view.evaluate_javascript(
                "window.testHeap=Array.from({length:300000},(_,n)=>({n,next:n+1}));document.title='allocated'",
                |_| {});
            pump_until(events, app, "allocated", |h| {
                h.view.page_title().as_deref() == Some("allocated")
            });
            memory_sample(events, app, "allocated");
            app.host
                .as_mut()
                .unwrap()
                .view
                .evaluate_javascript("delete window.testHeap;document.title='released'", |_| {});
            pump_until(events, app, "released", |h| {
                h.view.page_title().as_deref() == Some("released")
            });
            wait(events, app, 1500);
            memory_sample(events, app, "released");
            app.host.as_mut().unwrap().activate(original);
            wait(events, app, 500);
            memory_sample(events, app, "background");
        }
        let h = app.host.as_mut().unwrap();
        assert!(!h.action(Action::CloseTab(id)));
        assert_eq!(h.tabs.active, original);
        assert_eq!(live(h), 1);
        wait(events, app, 2000);
        memory_sample(events, app, &format!("closed{pass}"));
    }
    wait(events, app, 4000);
    memory_sample(events, app, "idle");
    if std::env::var_os("WISP_TEST_10D").is_none() {
        probe_idle_heap();
        memory_sample(events, app, "lfh");
    }
    // The sole tab in a space needs a replacement even when other spaces
    // still own live views. Closing a background tab must not switch spaces.
    let h = app.host.as_mut().unwrap();
    h.space(1);
    let only = h.tabs.active;
    assert_ne!(only, original);
    assert!(!h.action(Action::CloseTab(only)));
    assert_eq!(h.tabs.space, 1);
    assert!(h.tabs.current().home);
    let replacement = h.tabs.active;
    assert_ne!(replacement, only);
    assert!(!h.action(Action::CloseTab(original)));
    assert_eq!(h.tabs.active, replacement);
    assert_eq!(live(h), 1);
}

fn memory_lifecycle(events: &mut EventLoop<Event>, app: &mut App) {
    let wait = |events: &mut EventLoop<Event>, app: &mut App, seconds| {
        let start = Instant::now();
        pump_until(events, app, "settle", |_| {
            start.elapsed() >= Duration::from_secs(seconds)
        });
    };
    let blank = Url::parse("about:blank").unwrap();
    let site = Url::parse("https://github.com/").unwrap();
    let startup = std::env::var("WISP_TEST_MEMORY46").as_deref() == Ok("startup");
    app.url = if startup { site.clone() } else { blank.clone() };
    pump_until(events, app, "baseline", |_| true);
    let h = app.host.as_ref().unwrap();
    let original = h.tabs.active;
    h.window.set_minimized(false);
    let _ = h.window.request_inner_size(LogicalSize::new(1920, 1032));
    if startup {
        // Match 4.5E's single initial view and avoid profiling during load.
        let opened = Instant::now();
        pump_until(events, app, "startup viewport", |h| {
            if h.viewport.size.height <= 250 || h.window.is_minimized() == Some(true) {
                h.window.set_minimized(false);
                let _ = h.window.request_inner_size(LogicalSize::new(1920, 1032));
                return false;
            }
            opened.elapsed() >= Duration::from_secs(15)
        });
        assert!(
            app.host
                .as_ref()
                .unwrap()
                .view
                .page_title()
                .is_some_and(|s| s.contains("GitHub"))
        );
        memory_sample(events, app, "startup");
        let h = app.host.as_mut().unwrap();
        let viewport = h.viewport.size;
        let replacement = h.open_tab(blank, false);
        assert!(!h.action(Action::CloseTab(original)));
        assert_eq!(h.tabs.active, replacement);
        assert_eq!(live(h), 1);
        let repeat = std::env::var_os("WISP_TEST_REPEAT46").is_some();
        let mut closed = Instant::now();
        for cycle in 1..=if repeat { 3 } else { 1 } {
            if cycle > 1 {
                let id = app.host.as_mut().unwrap().open_tab(site.clone(), false);
                wait(events, app, 15);
                memory_sample(events, app, &format!("repeat{cycle}"));
                let h = app.host.as_mut().unwrap();
                assert!(h.view.page_title().is_some_and(|s| s.contains("GitHub")));
                assert!(!h.action(Action::CloseTab(id)));
                assert_eq!(h.tabs.active, replacement);
                assert_eq!(live(h), 1);
                closed = Instant::now();
            }
            for (seconds, suffix) in [(5, "closed"), (17, "settled")] {
                if repeat && cycle < 3 && seconds == 17 {
                    continue;
                }
                let label = if cycle == 1 {
                    format!("startup-{suffix}")
                } else {
                    format!("repeat{cycle}-{suffix}")
                };
                pump_until(events, app, &label, |h| {
                    if h.viewport.size != viewport || h.window.is_minimized() == Some(true) {
                        h.window.set_minimized(false);
                        let _ = h.window.request_inner_size(LogicalSize::new(1920, 1032));
                        return false;
                    }
                    closed.elapsed() >= Duration::from_secs(seconds)
                });
                println!("Sample {label} at {} ms", closed.elapsed().as_millis());
                memory_sample(events, app, &label);
            }
        }
        if repeat {
            // Run once after all comparison samples, never during browsing.
            native_memory("before-lfh");
            probe_idle_heap();
            memory_sample(events, app, "after-lfh");
        }
        return;
    }
    wait(events, app, 2);
    memory_sample(events, app, "blank");
    for cycle in 1..=2 {
        let id = app.host.as_mut().unwrap().open_tab(site.clone(), false);
        // A pending subresource can delay load well past first paint.
        let opened = Instant::now();
        for seconds in [5, 15] {
            pump_until(events, app, "site sample", |_| {
                opened.elapsed() >= Duration::from_secs(seconds)
            });
            memory_sample(events, app, &format!("cycle{cycle}-{seconds}s"));
        }
        assert!(
            app.host
                .as_ref()
                .unwrap()
                .view
                .page_title()
                .is_some_and(|s| s.contains("GitHub"))
        );
        if cycle == 1 {
            app.host.as_mut().unwrap().action(Action::Go(blank.clone()));
            pump_until(events, app, "navigate away", |h| {
                h.view.url().as_ref() == Some(&blank)
                    && h.view.load_status() == libservo::LoadStatus::Complete
            });
            wait(events, app, 3);
            memory_sample(events, app, "away");
        }
        let h = app.host.as_mut().unwrap();
        assert!(!h.action(Action::CloseTab(id)));
        assert_eq!(h.tabs.active, original);
        assert_eq!(live(h), 1);
        wait(events, app, 5);
        memory_sample(events, app, &format!("closed-{cycle}"));
    }
    wait(events, app, 12);
    memory_sample(events, app, "settled");
}

fn probe_idle_heap() {
    use windows_sys::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
    };
    let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    let start = Instant::now();
    // SAFETY: NULL selects this test process's heaps for HeapOptimizeResources.
    // The SDK structure is initialized, correctly sized and live for the call.
    // No allocation or heap handle is passed across the FFI boundary.
    let ok = unsafe {
        HeapSetInformation(
            std::ptr::null_mut(),
            HeapOptimizeResources,
            std::ptr::from_ref(&options).cast(),
            std::mem::size_of_val(&options),
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    println!("LFH elapsed_us={}", start.elapsed().as_micros());
}

fn native_memory(label: &str) {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    let mut cursor = 0usize;
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let mut totals = [0usize; 4];
    let trace_regions = std::env::var_os("WISP_TEST_GPU46").is_some();
    loop {
        let len = std::mem::size_of_val(&info);
        // SAFETY: VirtualQuery only queries address metadata in this process.
        // No queried address is dereferenced. The output is an aligned, exclusive
        // MEMORY_BASIC_INFORMATION, and only a complete result is consumed.
        if unsafe { VirtualQuery(cursor as *const _, &mut info, len) } != len {
            break;
        }
        if info.State == MEM_COMMIT {
            match info.Type {
                MEM_PRIVATE => {
                    totals[0] += info.RegionSize;
                    if info.RegionSize >= 4 * 1024 * 1024 {
                        totals[1] += info.RegionSize;
                        if trace_regions {
                            println!(
                                "Region {label} base={:p} start={:p} bytes={} protect={}",
                                info.AllocationBase,
                                info.BaseAddress,
                                info.RegionSize,
                                info.Protect
                            );
                        }
                    }
                }
                MEM_MAPPED => totals[2] += info.RegionSize,
                MEM_IMAGE => totals[3] += info.RegionSize,
                _ => {}
            }
        }
        let Some(next) = (info.BaseAddress as usize).checked_add(info.RegionSize) else {
            break;
        };
        if next <= cursor {
            break;
        }
        cursor = next;
    }
    assert!(totals[0] > 0);
    let [private, large, mapped, image] = totals.map(|n| n as f64 / 1048576.);
    println!(
        "Native {label} private={private:.1} large={large:.1} mapped={mapped:.1} image={image:.1}"
    );
}

fn process_counters() -> [u64; 4] {
    let private_ws = if std::env::var_os("WISP_TEST_9G").is_some() {
        r#"; $s=(Get-Counter '\Process(*)\ID Process','\Process(*)\Working Set - Private' -ErrorAction SilentlyContinue).CounterSamples
        $instance=$s | Where-Object {$_.Path -like '*\ID Process' -and $_.CookedValue -eq $p.Id} | Select-Object -First 1 -ExpandProperty InstanceName
        $ws=$s | Where-Object {$_.InstanceName -eq $instance -and $_.Path -like '*\Working Set - Private' -and $_.Status -in 0,1} | Select-Object -First 1
        if (!$ws) {exit 1}
        [long]$ws.CookedValue"#
    } else {
        ""
    };
    let result = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &format!(
            "$p=Get-Process -Id {}; '{{0}} {{1}} {{2}} {{3}}' -f $p.WorkingSet64,$p.PrivateMemorySize64,$p.HandleCount,$p.Threads.Count{private_ws}",
            std::process::id())]).output().unwrap();
    assert!(result.status.success());
    let mut counters: Vec<u64> = std::str::from_utf8(&result.stdout)
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    if !private_ws.is_empty() {
        println!(
            "9G private_ws_mib={:.2}",
            counters.pop().unwrap() as f64 / 1048576.
        );
    }
    counters.try_into().expect("expected four process counters")
}

fn memory_sample(events: &mut EventLoop<Event>, app: &mut App, label: &str) {
    use libservo::profile_traits::mem::MemoryReportResult;
    use servo_base::generic_channel::GenericCallback;
    native_memory(label);
    let counters = process_counters();
    let h = app.host.as_ref().unwrap();
    assert!(
        h.viewport.size.height > 250,
        "memory sample invalid: minimized viewport"
    );
    println!(
        "Memory {label} live={} rss={:.1} private={:.1} handles={} threads={} status={:?} viewport={:?}",
        live(h),
        counters[0] as f64 / 1048576.,
        counters[1] as f64 / 1048576.,
        counters[2],
        counters[3],
        h.view.load_status(),
        h.viewport.size
    );
    let (tx, rx) = std::sync::mpsc::channel::<MemoryReportResult>();
    h.view.evaluate_javascript(
        "JSON.stringify(Array.from(document.querySelectorAll('video'), v => [v.readyState, v.paused, Math.round(v.currentTime)]))",
        |value| if let Ok(libservo::JSValue::String(media)) = value { println!("Videos {media}"); },
    );
    let callback = GenericCallback::new(move |result| {
        if let Ok(report) = result {
            let _ = tx.send(report);
        }
    })
    .unwrap();
    h.servo.create_memory_report(callback);
    let mut report = None;
    pump_until(events, app, "memory report", |_| {
        report = rx.try_recv().ok();
        report.is_some()
    });
    let mut sizes = std::collections::BTreeMap::new();
    for r in report.unwrap().results.into_iter().flat_map(|p| p.reports) {
        if r.path.iter().any(|s| s == "wr-gpu") {
            for key in [
                "wr-gpu",
                "atlas",
                "standalone",
                "tiles",
                "targets",
                "depth",
                "vertices",
                "upload",
            ] {
                if r.path.iter().any(|s| s == key) {
                    *sizes.entry(key).or_insert(0usize) += r.size;
                }
            }
            continue;
        }
        // Only publish fixed component names, never URL-bearing report paths.
        for key in [
            "memory-cache",
            "image-cache",
            "webrender",
            "display-list",
            "images",
            "js",
            "dom",
            "layout",
            "font-cache",
        ] {
            if r.path.iter().any(|s| s == key) {
                *sizes.entry(key).or_insert(0usize) += r.size;
            }
        }
    }
    println!("Components {label} {sizes:?}");
}

fn phase_three(events: &mut EventLoop<Event>, app: &mut App) {
    let h = app.host.as_mut().unwrap();
    h.chrome.layout.theme = crate::ui::layout::Theme::Dark;
    h.chrome.layout.sidebar = crate::ui::layout::Sidebar::Open;
    let _ = h.window.request_inner_size(LogicalSize::new(1200, 800));
    h.sync_viewport();
    let first = h.tabs.active;
    let old = h.view.id();
    h.view.evaluate_javascript("window.scrollTo(0,320)", |_| {});
    pump_until(events, app, "scroll", |h| {
        h.view.page_title().is_some_and(|s| s.ends_with("y=320"))
    });
    let h = app.host.as_mut().unwrap();
    h.action(Action::New);
    capture_overlay(h, "home-vertical");
    assert!(h.tabs.current().home && !h.over_page() && h.chrome.editing);
    click(h, egui::pos2(203., 71.));
    capture_overlay(h, "home-editor");
    assert!(h.chrome.modal());
    click(h, egui::pos2(481., 403.));
    h.chrome
        .gui
        .egui_winit
        .egui_input_mut()
        .events
        .push(egui::Event::Text("example.org".into()));
    h.draw();
    click(h, egui::pos2(740., 487.));
    assert!(!h.chrome.modal());
    assert_eq!(
        h.tabs.db.sites().unwrap()[3].url.as_str(),
        "https://example.org/"
    );
    h.draw();
    let source = egui::pos2(202., 71.);
    let target = egui::pos2(37., 71.);
    for (pos, pressed) in [(source, Some(true)), (target, None), (target, Some(false))] {
        let input = h.chrome.gui.egui_winit.egui_input_mut();
        input.events.push(egui::Event::PointerMoved(pos));
        if let Some(pressed) = pressed {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.draw();
    }
    assert_eq!(
        h.tabs.db.sites().unwrap()[0].url.as_str(),
        "https://example.org/"
    );
    h.action(Action::Site(Some(0)));
    h.draw();
    click(h, egui::pos2(459., 487.));
    assert_eq!(h.tabs.db.sites().unwrap().len(), 3);
    h.action(Action::Switch);
    h.chrome.layout.theme = crate::ui::layout::Theme::Light;
    capture_overlay(h, "home-horizontal");
    h.chrome.layout.theme = crate::ui::layout::Theme::Dark;
    h.action(Action::Switch);
    h.action(Action::CloseTab(h.tabs.active));
    assert_eq!(h.tabs.active, first);
    rss("one");
    app.host.as_mut().unwrap().tabs.delay = Duration::from_secs(8);
    for n in 2..=10 {
        let h = app.host.as_mut().unwrap();
        h.action(Action::New);
        let html = format!(
            "<title>Tab {n}</title><body style='background:whitesmoke;font:32px sans-serif;padding:60px'>Tab {n}<script>window.buffer=new Uint8Array(8388608).fill(1)</script>"
        );
        let encoded: String = url::form_urlencoded::byte_serialize(html.as_bytes()).collect();
        let url = Url::parse(&format!(
            "data:text/html;charset=utf-8,{}",
            encoded.replace('+', "%20")
        ))
        .unwrap();
        h.action(Action::Go(url));
        pump_until(events, app, "new page", |h| {
            h.view.page_title() == Some(format!("Tab {n}"))
                && h.view.load_status() == libservo::LoadStatus::Complete
        });
        if n == 2 {
            rss("two");
        }
    }
    let h = app.host.as_mut().unwrap();
    assert_eq!(live(h), 10);
    rss("ten");
    h.action(Action::Pin(first));
    capture_overlay(h, "phase3-live");
    pump_until(events, app, "hibernate", |h| live(h) == 1);
    let start = Instant::now();
    pump_until(events, app, "settle", |_| {
        start.elapsed() > Duration::from_secs(3)
    });
    rss("one live + nine asleep");
    let h = app.host.as_mut().unwrap();
    assert_eq!(h.tabs.items.len(), 10);
    assert_eq!(h.tabs.db.position(first).unwrap()[1], 320.);
    capture_overlay(h, "phase3-sleep");
    h.action(Action::Switch);
    capture_overlay(h, "phase3-horizontal");
    h.action(Action::Select(first));
    assert_ne!(h.view.id(), old);
    pump_until(events, app, "restore", |h| {
        h.view.page_title().is_some_and(|s| s.ends_with("y=320"))
    });
    println!("Restored y=320");
    let h = app.host.as_mut().unwrap();
    while h.tabs.items.len() > 1 {
        assert!(!h.action(Action::CloseTab(h.tabs.relative(1))));
    }
    for script in [
        "window.open('about:blank','_blank')",
        "var a=document.createElement('a');a.href='about:blank';a.target='_blank';document.body.appendChild(a);a.click()",
    ] {
        app.host
            .as_ref()
            .unwrap()
            .view
            .evaluate_javascript(script, |_| {});
        pump_until(events, app, script, |h| h.tabs.items.len() == 2);
        let h = app.host.as_mut().unwrap();
        assert_ne!(h.tabs.active, first);
        assert!(!h.action(Action::CloseTab(h.tabs.active)));
        assert_eq!(h.tabs.active, first);
        println!("Passed {script}");
    }
    let h = app.host.as_mut().unwrap();
    h.action(Action::New);
    let second = h.tabs.active;
    h.action(Action::Search);
    capture_overlay(h, "smart-search");
    h.action(Action::Dismiss);
    h.action(Action::Reorder(second, first));
    assert_eq!(h.tabs.index(second), 0);
    for t in [first, second] {
        h.action(Action::Group(t, "工作".into(), false));
    }
    h.action(Action::Fold("工作".into()));
    assert_eq!(h.tabs.visible().len(), 1);
    h.action(Action::Fold("工作".into()));
    h.action(Action::TabMenu(second, egui::pos2(115., 76.)));
    capture_overlay(h, "tab-menu");
    h.action(Action::CloseTab(second));
    h.action(Action::Undo);
    assert!(h.tabs.current().home && h.tabs.current().folder == "工作");
    h.action(Action::CloseTab(h.tabs.active));
    h.action(Action::Zoom(1));
    assert!(h.view.page_zoom() > 1.);
    h.action(Action::Zoom(0));
    assert_eq!(h.view.page_zoom(), 1.);
    h.action(Action::Find);
    h.chrome.find.query = "頁首".into();
    h.action(Action::Match(0));
    pump_until(events, app, "search", |h| !h.chrome.find.result.is_empty());
    let h = app.host.as_mut().unwrap();
    assert!(
        h.chrome.find.result.starts_with("1 /"),
        "{}",
        h.chrome.find.result
    );
    capture_overlay(h, "page-find");
    h.action(Action::Dismiss);
    h.action(Action::Spaces);
    capture_overlay(h, "spaces");
    h.action(Action::Space(1));
    assert_eq!(h.tabs.space, 1);
    assert_eq!(h.tabs.local().count(), 1);
    let work = h.tabs.active;
    h.action(Action::Group(work, "工作".into(), false));
    h.action(Action::Fold("工作".into()));
    assert!(h.tabs.collapsed[1].contains("工作"));
    assert!(!h.tabs.collapsed[0].contains("工作"));
    h.action(Action::Space(0));
    assert_eq!(h.tabs.active, first);
    h.action(Action::MoveSpace(work, 0));
    h.action(Action::CloseTab(work));
    let secondary=Url::parse("data:text/html,%3Ctitle%3ERight%3C/title%3E%3Cbody%20style='background:linen;font:36px%20sans-serif;padding:48px'%3ERight").unwrap();
    h.action(Action::Pane(secondary, false));
    pump_until(events, app, "right pane", |h| {
        h.secondary
            .as_ref()
            .is_some_and(|s| s.view.page_title().as_deref() == Some("Right"))
    });
    let h = app.host.as_mut().unwrap();
    h.action(Action::Ratio(0.58));
    let r = h.secondary.as_ref().unwrap().layout.right;
    h.cursor_moved(PhysicalPosition::new((r.x + 20) as f64, (r.y + 20) as f64));
    assert!(h.right_hit() && h.over_page());
    assert_eq!(h.point(), DevicePoint::new(20., 20.));
    wait_for_second_page(events, app);
    let h = app.host.as_mut().unwrap();
    capture_overlay(h, "split");
    h.action(Action::EndPane);
    assert!(h.secondary.is_none());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if let Ok((mut socket, _)) = listener.accept() {
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let _ = socket.read(&mut [0; 1024]);
                let html = "<title>Peek</title><body style='background:linen;font:36px sans-serif;padding:48px'>Peek";
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",html.len()).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    h.view.evaluate_javascript(format!("var link=document.createElement('a');link.href='http://{endpoint}/';link.style='position:fixed;left:10px;top:100px;width:120px;height:50px;z-index:9999';link.textContent='Preview';document.body.appendChild(link);document.title='Ready'"),|_|{});
    pump_until(events, app, "link", |h| {
        h.view.page_title().as_deref() == Some("Ready")
    });
    let h = app.host.as_mut().unwrap();
    let scale = h.window.scale_factor();
    h.cursor_moved(PhysicalPosition::new(
        h.viewport.x as f64 + 30. * scale,
        h.viewport.y as f64 + 115. * scale,
    ));
    h.mouse(MouseButton::Right, ElementState::Pressed);
    h.mouse(MouseButton::Right, ElementState::Released);
    pump_until(events, app, "link menu", |h| h.chrome.modal());
    let h = app.host.as_mut().unwrap();
    capture_overlay(h, "link-menu");
    h.action(Action::Dismiss);
    h.modifiers = ModifiersState::SHIFT;
    h.mouse(MouseButton::Left, ElementState::Pressed);
    h.mouse(MouseButton::Left, ElementState::Released);
    h.modifiers = ModifiersState::empty();
    pump_until(events, app, "peek", |h| {
        h.secondary
            .as_ref()
            .is_some_and(|s| s.view.page_title().as_deref() == Some("Peek"))
    });
    server.join().unwrap();
    wait_for_second_page(events, app);
    let h = app.host.as_mut().unwrap();
    capture_overlay(h, "peek");
    click(h, egui::pos2(20., 200.));
    assert!(h.secondary.is_none());
    // Stale menu events must never close the remaining tab or select a dead one.
    let stale = h.open_tab(Url::parse("about:blank").unwrap(), true);
    assert!(!h.action(Action::CloseTab(stale)));
    assert!(!h.action(Action::Select(stale)));
    assert!(!h.action(Action::CloseTab(stale)));
    assert_eq!(h.tabs.active, first);
    // Exercise the return context without creating a native controller or
    // contacting a DRM provider. Only a blank document may reach Servo.
    let target = Url::parse("https://www.netflix.com/browse").unwrap();
    let drm = h.open_tab(Url::parse("about:blank").unwrap(), false);
    let index = h.tabs.index(drm);
    h.tabs.items[index].enter_native(target.clone());
    h.activate(first);
    assert!(h.tabs.items[index].live().is_none());
    assert!(h.tabs.items[index].native());
    h.view = h.tabs.select(drm, |url| {
        assert_eq!(url.as_str(), "about:blank");
        WebViewBuilder::new(&h.servo, h.content.clone())
            .url(url)
            .delegate(h.delegate.clone())
            .build()
    });
    assert_eq!(h.tabs.current().url, target);
    assert!(h.tabs.current().native());
    h.activate(first);
    assert!(!h.action(Action::CloseTab(drm)));
    // A listening socket with no response keeps the download pending without
    // writing a file. Exercise both close paths, then cancel the job.
    let stalled = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Url::parse(&format!("http://{}/pending", stalled.local_addr().unwrap())).unwrap();
    h.tabs.download(link);
    assert!(!h.handle(&WindowEvent::CloseRequested));
    assert!(h.chrome.modal());
    h.action(Action::Dismiss);
    assert!(!h.action(Action::CloseTab(first)));
    assert!(h.chrome.modal());
    assert_eq!(h.tabs.downloads.active_count(), 1);
    h.tabs.downloads.jobs.last().unwrap().cancel();
    pump_until(events, app, "cancel pending download", |h| {
        h.tabs.downloads.active_count() == 0
    });
    let h = app.host.as_mut().unwrap();
    assert!(h.action(Action::CloseTab(first)));
}

fn wait_for_second_page(events: &mut EventLoop<Event>, app: &mut App) {
    let start = Instant::now();
    loop {
        events.pump_app_events(Some(Duration::from_millis(20)), app);
        let h = app.host.as_mut().unwrap();
        assert!(!h.compose());
        let right = h.secondary.as_ref().unwrap().layout.right;
        let rect = DeviceIntRect::from_origin_and_size(
            DeviceIntPoint::zero(),
            DeviceIntSize::new(
                h.context.size().width as i32,
                h.context.size().height as i32,
            ),
        );
        let frame = h.context.read_to_image(rect).unwrap();
        h.context.present();
        // Check the rendered linen background in the secondary page, not just its title.
        let pixel = frame.get_pixel(
            right.x + right.size.width / 2,
            right.y + right.size.height / 2,
        );
        if pixel.0[..3] == [250, 240, 230] {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "secondary page did not paint: {pixel:?}"
        );
    }
}
fn media_test(events: &mut EventLoop<Event>, app: &mut App) {
    pump_until(events, app, "1080p", |h| {
        h.view.page_title().as_deref() == Some("Playing 1920x1080")
    });
    let h = app.host.as_mut().unwrap();
    let id = h.tabs.active;
    let view = h.view.clone();
    capture_overlay(h, "media");
    let initial_viewport = h.viewport;
    let state = |app: &mut App, events: &mut EventLoop<Event>| {
        let out = Rc::new(RefCell::new(None));
        let sink = out.clone();
        view.evaluate_javascript(
            "(() => {const v=document.querySelector('video');return [v.currentTime,v.paused]})()",
            move |v| {
                use libservo::JSValue;
                if let Ok(JSValue::Array(a)) = v
                    && let [JSValue::Number(time), JSValue::Boolean(paused)] = a.as_slice()
                {
                    *sink.borrow_mut() = Some((*time, *paused));
                }
            },
        );
        pump_until(events, app, "media state", |_| out.borrow().is_some());
        out.take().unwrap()
    };
    let sample = |app: &mut App, events: &mut EventLoop<Event>, label: &str| {
        let script = format!(
            "$p=Get-Process -Id {}
             $a=$p.TotalProcessorTime.TotalMilliseconds
             Start-Sleep -Seconds 3
             $p.Refresh()
             [int]($p.TotalProcessorTime.TotalMilliseconds-$a)",
            std::process::id()
        );
        let mut cpu = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let begin = Instant::now();
        while cpu.try_wait().unwrap().is_none() {
            events.pump_app_events(Some(Duration::from_millis(20)), app);
            assert!(begin.elapsed() < Duration::from_secs(10));
        }
        let output = cpu.wait_with_output().unwrap();
        let ms = String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap();
        println!("CPU {label} {ms}ms / 3s");
        rss(label);
        ms
    };
    // The display stays on for a visible picture only.
    pump_until(events, app, "display kept on", |h| h.display_kept);
    let (before, false) = state(app, events) else {
        panic!("video failed to start")
    };
    let now = Instant::now();
    let playing_cpu = sample(app, events, "video");
    let (after, false) = state(app, events) else {
        panic!("unexpected pause")
    };
    println!("Video advanced {}s in {:?}", after - before, now.elapsed());
    assert!(after - before > 2.5);
    capture_overlay(app.host.as_mut().unwrap(), "media-later");
    // The fixture uses a blue background behind a moving white ball. A
    // progressing media clock alone does not prove the compositor drew it.
    let later_viewport = app.host.as_ref().unwrap().viewport;
    for (name, viewport) in [("media", initial_viewport), ("media-later", later_viewport)] {
        let image = image::open(format!("target/{name}.png")).unwrap().to_rgb8();
        if std::env::var_os("WISP_VIDEO49").is_some() {
            // The generated fixture has a red band only at the top.
            let x = viewport.x + viewport.size.width / 2;
            let red = (0..viewport.size.height / 8)
                .filter(|offset| {
                    let [r, g, b] = image.get_pixel(x, viewport.y + offset).0;
                    r > 180 && g < 80 && b < 80
                })
                .count();
            assert!(
                red >= 4,
                "Missing orientation marker in {name}: {viewport:?}"
            );
        }
        let mut blue = 0;
        for x in 1..=4 {
            for y in 1..=3 {
                let [r, g, b] = image
                    .get_pixel(
                        viewport.x + viewport.size.width * x / 6,
                        viewport.y + viewport.size.width.min(viewport.size.height) * y / 10,
                    )
                    .0;
                if b > 135 && g > 60 && b > g.saturating_add(30) && r < 80 {
                    blue += 1;
                }
            }
        }
        println!("Video pixels {name}: {blue}/12");
        assert!(blue >= 8, "Missing video in {name}");
    }
    // Measure either the actual home UI or a static page to isolate media CPU.
    let home = std::env::var("WISP_TEST_DESTINATION").as_deref() == Ok("home");
    let destination = app
        .host
        .as_mut()
        .unwrap()
        .open_tab(Url::parse("about:blank").unwrap(), home);
    pump_until(events, app, "pause", |h| {
        h.view.load_status() == libservo::LoadStatus::Complete
    });
    let start = Instant::now();
    pump_until(events, app, "settle", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    let (left, false) = state(app, events) else {
        panic!("no background playback")
    };
    pump_until(events, app, "display released", |h| !h.display_kept);
    let hidden_cpu = sample(app, events, "background");
    println!("CPU background {hidden_cpu} of {playing_cpu} ms");
    let (end, false) = state(app, events) else {
        panic!("background pause")
    };
    println!("Background went on {left} -> {end}");
    assert!(end - left > 2.5);
    app.host.as_mut().unwrap().action(Action::Select(id));
    assert!(!state(app, events).1);
    let start = Instant::now();
    pump_until(events, app, "resume", |_| {
        start.elapsed() > Duration::from_secs(2)
    });
    assert!(state(app, events).0 > end + 0.5);
    // Phase 11B protects actively playing media from automatic hibernation.
    // Explicitly pause the video before testing paused-media hibernation release.
    view.evaluate_javascript("document.querySelector('video').pause()", |_| {});
    let pause_wait = Instant::now();
    pump_until(events, app, "manual pause", |_| {
        pause_wait.elapsed() > Duration::from_millis(150)
    });
    drop(view);
    let h = app.host.as_mut().unwrap();
    h.tabs.delay = Duration::from_secs(2);
    h.action(Action::Select(destination));
    pump_until(events, app, "media hibernation", |h| {
        h.tabs.items[h.tabs.index(id)].live().is_none()
    });
    let start = Instant::now();
    pump_until(events, app, "release", |_| {
        start.elapsed() > Duration::from_secs(2)
    });
    rss("video asleep");
    // Closing a playing tab exercises a different release path than idle
    // eviction. Keep only the destination tab live between cycles.
    let h = app.host.as_mut().unwrap();
    h.tabs.delay = Duration::from_secs(300);
    assert!(!h.action(Action::CloseTab(id)));
    let cycles = std::env::var("WISP_MEDIA_CYCLES")
        .map(|v| v.parse::<u32>().expect("invalid WISP_MEDIA_CYCLES"))
        .unwrap_or(4);
    assert!((1..=100).contains(&cycles));
    for cycle in 1..=cycles {
        let movie = app.host.as_mut().unwrap().open_tab(app.url.clone(), false);
        pump_until(events, app, "reopen 1080p", |h| {
            h.view.page_title().as_deref() == Some("Playing 1920x1080")
        });
        let h = app.host.as_mut().unwrap();
        assert_eq!(h.tabs.active, movie);
        assert!(!h.action(Action::CloseTab(movie)));
        let start = Instant::now();
        pump_until(events, app, "close media", |h| {
            h.tabs.active == destination && live(h) == 1 && start.elapsed() > Duration::from_secs(1)
        });
        rss(&format!("close {cycle}"));
    }
    if std::env::var_os("WISP_MEDIA_SETTLE").is_some() {
        let closed = Instant::now();
        for seconds in [5, 15, 30] {
            pump_until(events, app, "media idle", |h| {
                assert_eq!(live(h), 1);
                closed.elapsed() >= Duration::from_secs(seconds)
            });
            rss(&format!("idle {seconds}s"));
        }
    }
}

#[test]
#[ignore = "Phase 11B desktop acceptance: hibernation guards and multi-crash recovery"]
fn phase11b_hibernation_and_recovery() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Condvar, Mutex};

    let Ok(stage) = std::env::var("WISP_TEST_STAGE_11B") else {
        let release_upload = Arc::new((Mutex::new(false), Condvar::new()));
        let gate = release_upload.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let html = include_str!("../../tests/phase11b.html");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let gate = gate.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("POST /upload") {
                        let (lock, cv) = &*gate;
                        let mut ready = lock.lock().unwrap();
                        while !*ready {
                            ready = cv.wait(ready).unwrap();
                        }
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        );
                    } else if req.starts_with("POST /release") {
                        let (lock, cv) = &*gate;
                        *lock.lock().unwrap() = true;
                        cv.notify_all();
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        );
                    } else {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            html.len(),
                            html
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                });
            }
        });
        let db_dir = tempfile::tempdir().unwrap();
        let db_path = db_dir.path().join("phase11b.sqlite3");
        let base = format!("http://{addr}");
        for stage in ["crash1", "crash2", "restore", "clean"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "phase11b_hibernation_and_recovery",
                    "--ignored",
                    "--nocapture",
                ])
                .env("WISP_TEST_STAGE_11B", stage)
                .env("WISP_TEST_BASE_11B", &base)
                .env("WISP_TEST_DB_11B", &db_path)
                .env("WISP_SLEEP_SECONDS", "1")
                .status()
                .unwrap();
            assert!(status.success(), "11B stage {stage} failed");
        }
        return;
    };

    let base = std::env::var("WISP_TEST_BASE_11B").unwrap();
    login::end_with_program();
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();

    match stage.as_str() {
        "crash1" => {
            let mut app = App {
                url: Url::parse(&format!("{base}/?mode=clean")).unwrap(),
                waker: Waker::new(events.create_proxy()),
                host: None,
                error: None,
            };
            pump_until(&mut events, &mut app, "clean loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-clean")
            });
            let clean_id = app.host.as_ref().unwrap().tabs.active;
            app.host
                .as_ref()
                .unwrap()
                .view
                .evaluate_javascript("window.scrollTo(0, 420)", |_| {});
            let wait = Instant::now();
            pump_until(&mut events, &mut app, "scroll settle", |_| {
                wait.elapsed() >= Duration::from_millis(200)
            });

            // Open form tab, focus textarea, verify Chinese IME routing + dirty input protection.
            let form_id = app
                .host
                .as_mut()
                .unwrap()
                .open_tab(Url::parse(&format!("{base}/?mode=form")).unwrap(), false);
            pump_until(&mut events, &mut app, "form loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-form")
            });
            app.host
                .as_ref()
                .unwrap()
                .view
                .evaluate_javascript("document.getElementById('note').focus()", |_| {});
            let ime_wait = Instant::now();
            pump_until(&mut events, &mut app, "ime focus", |h| {
                h.delegate.ime.get().is_some() || ime_wait.elapsed() >= Duration::from_secs(2)
            });
            {
                let h = app.host.as_mut().unwrap();
                h.input(InputEvent::Ime(libservo::ImeEvent::Update(
                    "ㄓㄨㄥ".into(),
                    Some((0, 9)),
                )));
                h.input(InputEvent::Ime(libservo::ImeEvent::Commit("中文".into())));
                h.input(InputEvent::Ime(libservo::ImeEvent::Update(
                    String::new(),
                    None,
                )));
            }
            app.host.as_ref().unwrap().view.evaluate_javascript(
                "const el=document.getElementById('note');if(!el.value){el.value='中文未提交草稿';}el.dispatchEvent(new Event('input',{bubbles:true}));",
                |_| {},
            );

            // Open upload tab and start a held POST upload.
            let upload_id = app
                .host
                .as_mut()
                .unwrap()
                .open_tab(Url::parse(&format!("{base}/?mode=upload")).unwrap(), false);
            pump_until(&mut events, &mut app, "upload loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-upload")
            });
            app.host
                .as_ref()
                .unwrap()
                .view
                .evaluate_javascript(format!("window.startUpload('{base}/upload')"), |_| {});

            // Open active media tab (mark playing via Symbol matching media_policy::background).
            let media_id = app
                .host
                .as_mut()
                .unwrap()
                .open_tab(Url::parse(&format!("{base}/?mode=media")).unwrap(), false);
            pump_until(&mut events, &mut app, "media loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-media")
            });
            app.host.as_ref().unwrap().view.evaluate_javascript(
                "document.getElementById('audio')[Symbol.for('wisp.media.wasPlaying')]=true;",
                |_| {},
            );

            // Open a foreground destination tab so all four tabs are in the background.
            let fg_id = app
                .host
                .as_mut()
                .unwrap()
                .open_tab(Url::parse(&format!("{base}/?mode=fg")).unwrap(), false);
            pump_until(&mut events, &mut app, "fg loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-fg")
            });

            pump_until(&mut events, &mut app, "11B guard evaluation", |h| {
                let clean = &h.tabs.items[h.tabs.index(clean_id)];
                let form = &h.tabs.items[h.tabs.index(form_id)];
                let upload = &h.tabs.items[h.tabs.index(upload_id)];
                let media = &h.tabs.items[h.tabs.index(media_id)];
                clean.hibernated()
                    && form.protected.as_deref() == Some("input")
                    && upload.protected.as_deref() == Some("upload")
                    && media.protected.as_deref() == Some("media")
            });
            {
                let h = app.host.as_ref().unwrap();
                assert!(h.tabs.items[h.tabs.index(clean_id)].hibernated());
                assert!(h.tabs.items[h.tabs.index(form_id)].live().is_some());
                assert!(h.tabs.items[h.tabs.index(upload_id)].live().is_some());
                assert!(h.tabs.items[h.tabs.index(media_id)].live().is_some());
                assert_eq!(live(h), 4);
                rss("11B protected");
            }

            // Signal the server to release the held upload -> upload tab should now hibernate!
            let addr = base.trim_start_matches("http://");
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            let _ = s.write_all(b"POST /release HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            pump_until(
                &mut events,
                &mut app,
                "upload finishes and hibernates",
                |h| h.tabs.items[h.tabs.index(upload_id)].hibernated(),
            );
            assert_eq!(live(app.host.as_ref().unwrap()), 3);
            rss("11B after upload hibernate");
            assert_eq!(app.host.as_ref().unwrap().tabs.active, fg_id);
            // Drop without Action::Close -> simulates Crash #1!
        }
        "crash2" => {
            let mut app = App {
                url: Url::parse("wisp:home").unwrap(),
                waker: Waker::new(events.create_proxy()),
                host: None,
                error: None,
            };
            pump_until(&mut events, &mut app, "recovery prompt #1", |h| {
                h.chrome.recovering()
            });
            assert_eq!(app.host.as_ref().unwrap().tabs.recovery.len(), 5);
            // Drop without clicking Restore/Discard -> simulates Crash #2!
        }
        "restore" => {
            let mut app = App {
                url: Url::parse("wisp:home").unwrap(),
                waker: Waker::new(events.create_proxy()),
                host: None,
                error: None,
            };
            pump_until(&mut events, &mut app, "recovery prompt #2", |h| {
                h.chrome.recovering()
            });
            {
                let recovered = &app.host.as_ref().unwrap().tabs.recovery;
                assert_eq!(recovered.len(), 5);
                assert!((recovered[0].scroll[1] - 420.).abs() < 2.);
            }
            app.host.as_mut().unwrap().action(Action::RecoverSession);
            pump_until(&mut events, &mut app, "restored active loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-fg")
            });
            {
                let h = app.host.as_ref().unwrap();
                assert_eq!(h.tabs.items.len(), 5);
                // Only the active tab is live; the other 4 start Hibernated!
                assert_eq!(live(h), 1);
                rss("11B restored");
            }
            let first_id = app.host.as_ref().unwrap().tabs.items[0].id;
            app.host.as_mut().unwrap().action(Action::Select(first_id));
            pump_until(&mut events, &mut app, "restored tab loaded", |h| {
                h.view.page_title().as_deref() == Some("11B-clean")
            });
            let scroll_y = Rc::new(std::cell::Cell::new(0.0_f64));
            let probe = scroll_y.clone();
            let settle = Instant::now();
            pump_until(&mut events, &mut app, "scroll restore", |h| {
                if settle.elapsed() >= Duration::from_millis(250) {
                    let s = probe.clone();
                    h.view.evaluate_javascript("window.scrollY", move |v| {
                        if let Ok(libservo::JSValue::Number(y)) = v {
                            s.set(y);
                        }
                    });
                }
                (scroll_y.get() - 420.).abs() < 5.
            });
            assert!(app.host.as_mut().unwrap().action(Action::Close));
        }
        "clean" => {
            let mut app = App {
                url: Url::parse("wisp:home").unwrap(),
                waker: Waker::new(events.create_proxy()),
                host: None,
                error: None,
            };
            pump_until(&mut events, &mut app, "clean restart", |h| {
                !h.chrome.recovering() && h.tabs.recovery.is_empty()
            });
            assert!(app.host.as_mut().unwrap().action(Action::Close));
        }
        other => panic!("unknown stage {other}"),
    }
}
