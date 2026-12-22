//! Pages look as they do in Chromium: text, emoji, form controls, clips and the user's own fonts.
use super::login::{Browser, respond, serve};
use super::*;

const PAGE: &str = include_str!("../../tests/display.html");

/// The colors inside of an element, as shown in the window.
fn pixels(b: &mut Browser, id: &str) -> image::RgbaImage {
    let place = b.js(&format!(
        "(()=>{{const r=$('{id}').getBoundingClientRect();return [r.x,r.y,r.width,r.height].map(v=>Math.round(v*devicePixelRatio)).join()}})()"
    ));
    let place: Vec<u32> = place.split(',').map(|v| v.parse().unwrap()).collect();
    let host = b.host();
    host.draw();
    assert!(!host.compose());
    let size = host.context.size();
    let page = host.viewport;
    let image = host
        .context
        .read_to_image(DeviceIntRect::from_origin_and_size(
            DeviceIntPoint::zero(),
            DeviceIntSize::new(size.width as i32, size.height as i32),
        ))
        .unwrap();
    host.context.present();
    image::imageops::crop_imm(
        &image,
        page.x as u32 + place[0],
        page.y as u32 + place[1],
        place[2],
        place[3],
    )
    .to_image()
}

fn near(pixel: &image::Rgba<u8>, color: [u8; 3]) -> bool {
    std::iter::zip(pixel.0, color).all(|(a, b)| a.abs_diff(b) < 12)
}

fn share(image: &image::RgbaImage, test: impl Fn(&image::Rgba<u8>) -> bool) -> f32 {
    image.pixels().filter(|pixel| test(pixel)).count() as f32 / image.pixels().len() as f32
}

fn settle(b: &mut Browser) {
    let start = Instant::now();
    b.wait("settle", |h| {
        h.window.request_redraw();
        start.elapsed() > Duration::from_millis(600)
    });
}

/// Inline icons follow a change of an attribute far above them, as when a site darkens its header.
#[test]
#[ignore = "requires a Windows desktop: colors of inline icons"]
fn icon_colors() {
    let port = serve(|line, _| match line {
        "GET /" => respond(
            "200 OK",
            "",
            &super::login::page(
                "Icons",
                r#"<style>
                body{margin:20px} svg{width:40px;height:40px;display:block}
                header{color:#c00000;--ink:#c00000}
                header[dark]{color:#00a000;--ink:#00a000}
                header .outer{fill:#c00000} header[dark] .outer{fill:#00a000}
                .current svg{fill:currentColor}
                header .own path{fill:#c00000} header[dark] .own path{fill:#00a000}
                .rule path{fill:var(--ink)}
                </style><header id="top"><div><div>
                <div class="outer"><svg id="inherit" viewBox="0 0 9 9"><path d="M0 0H9V9H0z"/></svg></div>
                <div class="current"><svg id="current" viewBox="0 0 9 9"><g><path d="M0 0H9V9H0z"/></g></svg></div>
                <svg id="attribute" viewBox="0 0 9 9"><g><path fill="currentColor" d="M0 0H9V9H0z"/></g></svg>
                <svg id="stroke" viewBox="0 0 9 9" stroke="currentColor" stroke-width="9" fill="none"><path d="M0 4.5H9"/></svg>
                <div class="own"><svg id="child" viewBox="0 0 9 9"><path d="M0 0H9V9H0z"/></svg></div>
                <div class="rule"><svg id="deep" viewBox="0 0 9 9"><g><g><path d="M0 0H9V9H0z"/></g></g></svg></div>
                <svg id="fixed" viewBox="0 0 9 9"><path fill="blue" d="M0 0H9V9H0z"/></svg>
                </div></div></header><script>window.$=id=>document.getElementById(id)</script>"#,
            ),
        ),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Icons");
    settle(&mut b);
    let check = |b: &mut Browser, color: [u8; 3], when: &str| {
        for id in ["inherit", "current", "attribute", "stroke", "child", "deep"] {
            let image = pixels(b, id);
            let part = share(&image, |p| near(p, color));
            assert!(part > 0.9, "{id} {when}: {part}");
        }
        let image = pixels(b, "fixed");
        assert!(share(&image, |p| near(p, [0, 0, 255])) > 0.9, "{when}");
    };
    check(&mut b, [192, 0, 0], "at first");
    for (code, color, when) in [
        ("$('top').setAttribute('dark','')", [0, 160, 0], "dark"),
        (
            "$('top').removeAttribute('dark')",
            [192, 0, 0],
            "light again",
        ),
    ] {
        b.run(code);
        settle(&mut b);
        check(&mut b, color, when);
    }
    // Following the colors must come to rest.
    b.run("window.seen=0;document.addEventListener('wisp-svg-style',()=>seen++,true);$('top').setAttribute('dark','')");
    settle(&mut b);
    let seen = b.js("seen");
    settle(&mut b);
    assert_eq!(b.js("seen"), seen);
    println!("icons ok, {seen} notices");
}

#[test]
#[ignore = "requires a Windows desktop: text, emoji, controls, clips and fonts"]
fn display_and_fonts() {
    let files = serve(|line, request| {
        // Only a request with an origin is answered for other sites, like many file hosts do.
        let cross = if request.to_ascii_lowercase().contains("\r\norigin:") {
            "Access-Control-Allow-Origin: *\r\n"
        } else {
            ""
        };
        let body = match line {
            "GET /shared.css" => "#styled{color:rgb(1,2,3)}",
            _ => "",
        };
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nCache-Control: max-age=600\r\n{cross}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    });
    let port = serve(move |line, _| match line {
        "GET /" => respond(
            "200 OK",
            "",
            &PAGE.replace("FILES", &format!("http://127.0.0.1:{files}")),
        ),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Display 😀");
    settle(&mut b);
    capture_overlay(b.host(), "display");

    // A stylesheet that was prefetched with an empty `crossorigin` can be used afterwards.
    b.expect("getComputedStyle($('styled')).color", "rgb(1, 2, 3)");

    // Text that is cut keeps its full width for scripts, and a line limit sets the height.
    b.expect("$('cut').scrollWidth>$('cut').clientWidth", "true");
    b.expect("$('cut').clientWidth", "120");
    b.expect("$('two').clientHeight", "40");
    let end = pixels(&mut b, "cut");
    let dark = |p: &image::Rgba<u8>| p.0[0] < 128;
    let edge = image::imageops::crop_imm(&end, end.width() - 3, 0, 3, end.height() / 2).to_image();
    assert_eq!(share(&edge, dark), 0., "the ellipsis ends before the edge");
    println!("text ok");

    let emoji = pixels(&mut b, "emoji");
    let colorful =
        |p: &image::Rgba<u8>| p.0[..3].iter().max().unwrap() - p.0[..3].iter().min().unwrap() > 90;
    assert!(share(&emoji, colorful) > 0.08, "emoji have colors");
    let gradient = pixels(&mut b, "gradient");
    assert!(share(&gradient, |p| p.0[0] > 200 && p.0[2] < 80) > 0.02);
    assert!(share(&gradient, |p| p.0[2] > 200 && p.0[0] < 80) > 0.02);
    assert!(
        share(&gradient, |p| near(p, [255; 3])) > 0.3,
        "only the glyphs are painted"
    );
    println!("colors ok");

    let shape = |b: &mut Browser, id: &str| {
        let image = pixels(b, id);
        share(&image, |p| near(p, [0, 0, 255]))
    };
    let ring = shape(&mut b, "ring");
    assert!((0.55..0.62).contains(&ring), "{ring}");
    let triangle = shape(&mut b, "triangle");
    assert!((0.48..0.52).contains(&triangle), "{triangle}");
    let half = shape(&mut b, "half");
    assert!((0.49..0.51).contains(&half), "{half}");
    assert_eq!(shape(&mut b, "nothing"), 0.);
    // The hole of the ring belongs to what is behind it.
    b.expect(
        "(()=>{const r=$('ring').getBoundingClientRect();return document.elementFromPoint(r.x+50,r.y+50)===$('ring')||document.elementFromPoint(r.x+50,r.y+10)!==$('ring')})()",
        "false",
    );
    println!("clips ok");

    let filled = |b: &mut Browser, id: &str, color: [u8; 3]| {
        let image = pixels(b, id);
        share(&image, |p| near(p, color))
    };
    assert!(filled(&mut b, "checked", [255, 0, 0]) > 0.5, "accent color");
    assert!(
        filled(&mut b, "bare", [255; 3]) > 0.95,
        "no appearance, no box"
    );
    let copied = filled(&mut b, "copy", [255, 0, 0]);
    assert!(
        (0.2..0.3).contains(&copied),
        "a copied icon keeps its scale: {copied}"
    );
    let arrow = pixels(&mut b, "select");
    assert!(share(&arrow, dark) > 0.01, "the arrow of a select");
    let arrow = pixels(&mut b, "plain");
    assert_eq!(
        share(&arrow, dark),
        0.,
        "a select without appearance has no arrow"
    );
    b.click("bare");
    b.expect("$('bare').checked", "true");
    println!("controls ok");

    // The user's font applies after a reload, first only where the page leaves the choice.
    let widths = "['generic','named','mono','icon'].map(i=>$(i).offsetWidth).join()";
    let list = |b: &mut Browser| -> Vec<u32> {
        b.js(widths)
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect()
    };
    let before = list(&mut b);
    let mut choose = |text: &str, monospace: &str, everywhere: bool| {
        b.host().action(Action::SetFonts(fonts::UserFonts {
            text: text.into(),
            monospace: monospace.into(),
            everywhere,
        }));
        settle(&mut b);
        capture_overlay(b.host(), &format!("display-fonts-{everywhere}"));
        b.host().action(Action::Dismiss);
        b.run("document.title='old'");
        b.host().action(Action::Reload);
        b.title("Display 😀");
        settle(&mut b);
        list(&mut b)
    };
    let own = choose("Impact", "Courier New", false);
    assert!(
        own[0] != before[0] && own[1] == before[1],
        "{before:?} {own:?}"
    );
    assert!(
        own[2] != before[2] && own[3] == before[3],
        "{before:?} {own:?}"
    );
    let all = choose("Impact", "Courier New", true);
    assert!(all[0] == own[0] && all[1] == own[0], "{own:?} {all:?}");
    assert!(all[2] == own[2] && all[3] == before[3], "{own:?} {all:?}");
    assert_eq!(choose("", "", false), before);
    println!("fonts ok");
}

/// A window that comes back shows the page as it was, without laying it out for another size.
#[test]
#[ignore = "requires a Windows desktop: minimizing and restoring"]
fn window_restore() {
    let port = serve(|line, _| match line {
        "GET /" => respond(
            "200 OK",
            "",
            &super::login::page(
                "Restore",
                "<script>window.$=id=>document.getElementById(id);window.sizes=[];\
                 addEventListener('resize',()=>sizes.push(innerWidth+'x'+innerHeight))</script>\
                 <div style='height:3000px'>text</div>",
            ),
        ),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Restore");
    for maximized in [false, true] {
        b.host().window.set_maximized(maximized);
        settle(&mut b);
        settle(&mut b);
        let before = b.js("innerWidth+'x'+innerHeight");
        let size = b.host().context.size();
        b.run("sizes.length=0");
        b.host().window.set_minimized(true);
        b.wait("minimize", |h| h.window.is_minimized() == Some(true));
        let start = Instant::now();
        b.wait("minimized", |_| {
            start.elapsed() > Duration::from_millis(1500)
        });
        println!("minimized as {:?}", b.host().window.inner_size());
        b.host().window.set_minimized(false);
        b.wait("restore", |h| !h.suspended && h.context.size() == size);
        settle(&mut b);
        settle(&mut b);
        assert_eq!(b.js("innerWidth+'x'+innerHeight"), before);
        assert_eq!(b.js("sizes.join()"), "", "maximized {maximized}");
        println!("restored {before}");
    }
}
