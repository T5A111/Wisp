use super::*;
use crate::App;
use crate::engine::delegate::Event;
use libservo::{DeviceIntPoint, DeviceIntRect, DeviceIntSize};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoop;
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::windows::EventLoopBuilderExtWindows;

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

#[test]
#[ignore = "requires a Windows desktop and an OpenGL driver"]
fn render_scroll_resize() {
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
        assert!(title.starts_with("Ready 8,8,"));
        assert_eq!(
            title
                .matches(" xmlns=\"http://www.w3.org/2000/svg\"")
                .count(),
            1
        );
        capture_overlay(h, "images42");
        let pixels = image::open("target/images42.png").unwrap().to_rgb8();
        let p = h.viewport;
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
            if matches!(
                *name,
                "svg" | "use" | "dynamic" | "svg-img" | "webp" | "picture"
            ) {
                assert_eq!([sample(1), sample(3)], [[55, 168, 121]; 2], "{name}");
            }
        }
        rss("images");
        return;
    }
    if std::env::var_os("WISP_TEST_OBSERVER").is_some() {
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
            "youtube" => "https://www.youtube.com/results?search_query=big+buck+bunny",
            _ => panic!("unknown test site"),
        })
        .unwrap();
        let start = Instant::now();
        let mut last_status = None;
        pump_until(&mut events, &mut app, "site startup", |_| true);
        let window = &app.host.as_ref().unwrap().window;
        if window.is_minimized() == Some(true) {
            window.set_minimized(false);
        }
        let _ = window.request_inner_size(LogicalSize::new(1200, 800));
        pump_until(&mut events, &mut app, "site", |h| {
            let status = h.view.load_status();
            if last_status != Some(status) {
                println!("Host {:?} at {} ms", status, start.elapsed().as_millis());
                last_status = Some(status);
            }
            start.elapsed() > Duration::from_secs(15)
        });
        let h = app.host.as_mut().unwrap();
        println!("Site viewport {:?}", h.viewport.size);
        assert!(h.viewport.size.height > 250, "site viewport minimized");
        h.view
            .evaluate_javascript("window.__wispSiteReport?.()", |v| {
                if let Ok(libservo::JSValue::String(json)) = v {
                    println!("Metrics {json}");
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
        let mode = if std::env::var_os("WISP_TEST_SITE_OBSERVER").is_some() {
            "after"
        } else {
            "before"
        };
        capture_overlay(app.host.as_mut().unwrap(), &format!("{site}-{mode}"));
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
    click(host, egui::pos2(27., 69.));
    assert!(host.chrome.modal() && !host.over_page());
    capture_overlay(host, "glass-menu");
    click(host, egui::pos2(94., 268.));
    assert!(host.chrome.modal());
    capture_overlay(host, "settings-center");
    host.action(Action::Settings);
    capture_overlay(host, "glass-settings");
    assert!(!host.over_page());
    click(host, egui::pos2(669., 294.));
    assert_eq!(host.chrome.layout.theme, crate::ui::layout::Theme::Obsidian);
    host.action(Action::Dismiss);
    capture_overlay(host, "glass-obsidian");
    host.action(Action::Search);
    capture_overlay(host, "glass-search");
    assert!(host.chrome.editing && !host.over_page());
    host.action(Action::Dismiss);
    host.draw();
    host.chrome.layout.theme = crate::ui::layout::Theme::Light;
    click(host, egui::pos2(23., 21.));
    assert!(host.chrome.layout.horizontal);
    until(&mut events, &mut app, |t| {
        t.contains("2 col") && t != before && t.rsplit("y=").next() == before.rsplit("y=").next()
    });
    let host = app.host.as_ref().unwrap();
    assert_eq!(id, host.view.id());
    let host = app.host.as_mut().unwrap();
    click(host, egui::pos2(23., 18.));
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
            "Timeout {what}, live {}, title {:?}, status {:?}",
            live(host),
            host.view.page_title(),
            host.view.load_status()
        );
    }
}
fn live(h: &ServoHost) -> usize {
    h.tabs.items.iter().filter(|t| t.live().is_some()).count()
}
fn rss(label: &str) {
    let result = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            &format!("(Get-Process -Id {}).WorkingSet64", std::process::id()),
        ])
        .output()
        .unwrap();
    let bytes = String::from_utf8(result.stdout)
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    println!("RSS {label} {:.2} MiB", bytes as f64 / 1048576.);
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
    click(h, egui::pos2(203., 113.));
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
    let source = egui::pos2(202., 113.);
    let target = egui::pos2(37., 113.);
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
    let (paused, true) = state(app, events) else {
        panic!("background playback")
    };
    view.evaluate_javascript("document.querySelector('video').play()", |_| {});
    let paused_cpu = sample(app, events, "background");
    assert!(
        paused_cpu < playing_cpu / 2,
        "background CPU did not fall sufficiently"
    );
    let (end, true) = state(app, events) else {
        panic!("background restart")
    };
    println!("Background paused {paused} -> {end}");
    assert!((end - paused).abs() < 0.3);
    app.host.as_mut().unwrap().action(Action::Select(id));
    assert!(state(app, events).1);
    view.evaluate_javascript("document.querySelector('video').play()", |_| {});
    let start = Instant::now();
    pump_until(events, app, "resume", |_| {
        start.elapsed() > Duration::from_secs(2)
    });
    assert!(state(app, events).0 > end + 0.5);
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
    for cycle in 1..=4 {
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
}
