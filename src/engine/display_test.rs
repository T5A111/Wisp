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

#[test]
#[ignore = "requires a Windows desktop: dark colors for pages without a dark design"]
fn dark_pages() {
    use crate::ui::layout::Theme;
    let port = serve(|_, _| {
        respond(
            "200 OK",
            "",
            &super::login::page(
                "Dark",
                r##"<style>div,svg{width:60px;height:40px;display:block}
                @media (prefers-color-scheme:dark){#own{background:#00c000}}</style>
                <div id="none"></div><div id="white" style="background:#fff"></div>
                <div id="night" style="background:#101418"></div><div id="own"></div>
                <div id="text" style="font:40px/40px sans-serif;color:#000">███</div>
                <div id="pale" style="font:40px/40px sans-serif;color:#eee">███</div>
                <svg id="icon" viewBox="0 0 9 9" preserveAspectRatio="none"><path d="M0 0H9V9H0z"/></svg>
                <img id="photo" width=60 height=40 src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'><rect width='99' height='99' fill='white'/></svg>">
                <script>window.$=id=>document.getElementById(id)</script>"##,
            ),
        )
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Dark");
    b.host().chrome.layout.theme = Theme::Dark;
    let light = |p: &image::Rgba<u8>| p.0[..3].iter().all(|c| *c > 200);
    let dark = |p: &image::Rgba<u8>| p.0[..3].iter().all(|c| *c < 45);
    let green = |p: &image::Rgba<u8>| near(p, [0, 192, 0]);
    let mut check = |b: &mut Browser, mode: u64, expected: [f32; 8]| {
        b.host().action(Action::DarkPages(mode));
        settle(b);
        settle(b);
        let ids = ["none", "white", "night", "text", "pale", "icon", "photo"];
        for (id, expected) in std::iter::zip(ids, expected) {
            let part = share(&pixels(b, id), light);
            println!("{mode} {id} {part}");
            assert!((part - expected).abs() < 0.15, "{mode} {id}: {part}");
        }
        let own = share(&pixels(b, "own"), green);
        assert!((own - expected[7]).abs() < 0.1, "{mode} own: {own}");
    };
    // A page never hears of the theme, decides itself, or becomes dark.
    check(&mut b, 0, [1., 1., 0., 0., 1., 0., 1., 0.]);
    check(&mut b, 1, [1., 1., 0., 0., 1., 0., 1., 1.]);
    check(&mut b, 0, [1., 1., 0., 0., 1., 0., 1., 0.]);
    check(&mut b, 1, [1., 1., 0., 0., 1., 0., 1., 1.]);
    check(&mut b, 2, [0., 0., 0., 1., 1., 1., 1., 0.]);
    assert!(share(&pixels(&mut b, "white"), dark) > 0.95);
    // One site stays as it is.
    b.host().action(Action::LightSite("127.0.0.1".into()));
    check(&mut b, 2, [1., 1., 0., 0., 1., 0., 1., 0.]);
    b.host().action(Action::LightSite("127.0.0.1".into()));
    check(&mut b, 1, [1., 1., 0., 0., 1., 0., 1., 1.]);
}

#[test]
#[ignore = "requires a Windows desktop: general causes found by the site check"]
fn site_findings() {
    let port = serve(|line, _| match line {
        "GET /" => respond(
            "200 OK",
            "",
            &super::login::page(
                "Findings",
                r##"<style>
                body{margin:0} svg,.box{width:40px;height:40px;display:block}
                .outer{display:flex;flex-direction:column;min-height:300px;width:90px;position:absolute;right:0;top:0}
                .outer .outer{position:static;flex:1 1 auto;min-height:0}
                .inner{display:flex;flex:1 1 auto;flex-direction:column;justify-content:center}
                .middle{height:60px}
                #mask::after{content:"";display:block;width:100%;height:100%;background-color:#c00000;mask-image:url(/shape.svg)}
                #picture{background:url(/shape.svg)}
                @keyframes enter{0%{opacity:0}100%{opacity:1}}
                .shown{background:blue}
                @scope(.outside) to (.limit){.shown{background:#c00000}}
                #entered{animation:.1s both enter;background:#c00000}
                </style>
                <svg id="outside" fill="#c00000"><use href="/icons.svg#box"/></svg>
                <svg id="nested" fill="#c00000"><use xlink:href="/icons.svg#again"/></svg>
                <svg style="display:none"><defs><path id="half" d="M0 0H20V40H0z"/></defs></svg>
                <svg id="inside" fill="#c00000"><use xlink:href="#half" x="20"/></svg>
                <div class="box" id="mask"></div><div class="box" id="picture"></div>
                <div class="outer"><div class="outer"><div class="inner"><div class="middle"></div></div></div></div>
                <div class="box" id="shadow"></div><div class="box" id="entered"></div>
                <div class="outside"><div class="box shown" id="scoped"></div>
                <div class="limit"><div class="box shown" id="beyond"></div></div></div>
                <svg id="lengths"><path d="M0 0H30V40"/><circle r="10"/><rect width="10" height="20"/><path/></svg>
                <script>window.$=id=>document.getElementById(id);
                $('shadow').attachShadow({mode:'closed'}).innerHTML='<style>svg{display:block;width:40px;height:40px}.a{fill:#c00000}</style><svg viewBox="0 0 9 9"><path class="a" d="M0 0H9V9H0z"/></svg>'</script>"##,
            ),
        ),
        "GET /icons.svg" => svg(
            r##"<symbol id="box" viewBox="0 0 640 640"><path d="M0 0H640V640H0z"/></symbol>
            <symbol id="again" viewBox="0 0 640 640"><use href="#plain"/></symbol>
            <path id="plain" d="M0 0H640V640H0z"/>"##,
        ),
        // The upper left quarter is empty.
        "GET /shape.svg" => svg(r##"<path fill="#c00000" d="M320 0H640V640H0V320H320z"/>"##),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Findings");
    settle(&mut b);
    settle(&mut b);
    // Many scripts write into documents of their own. The clock of the page goes on.
    b.run("window.before=document.timeline.currentTime;const d=document.implementation.createHTMLDocument('');d.open();d.write('x');d.close();$('entered').parentNode.style.color='#010101'");
    settle(&mut b);
    assert_eq!(b.js("document.timeline.currentTime>before"), "true");
    let red = |p: &image::Rgba<u8>| near(p, [192, 0, 0]);
    for (id, expected) in [
        ("outside", 1.),
        ("nested", 1.),
        ("inside", 0.5),
        ("mask", 0.75),
        ("picture", 0.75),
        ("shadow", 1.),
        ("entered", 1.),
        ("scoped", 1.),
        ("beyond", 0.),
    ] {
        let part = share(&pixels(&mut b, id), red);
        println!("{id} {part}");
        assert!((part - expected).abs() < 0.08, "{id}: {part}");
    }
    let top = b.js("Math.round(document.querySelector('.middle').getBoundingClientRect().y)");
    assert_eq!(top, "120", "centered in a nested column");
    let lengths = b.js(
        "[...$('lengths').children].map(e=>Math.round(e.getTotalLength())).join()+' '+(p=>p.x+','+p.y)($('lengths').firstChild.getPointAtLength(50))",
    );
    assert_eq!(lengths, "70,63,60,0 30,20");
    let rules = b.js("[...document.styleSheets[0].cssRules].filter(r=>/Scope/.test(r.constructor.name)).map(r=>r.constructor.name+r.cssRules.length+r.start+r.end).join()");
    assert_eq!(rules, "CSSScopeRule1.outside.limit");
    // Text without an element around it has no boxes.
    let rects = b.js("(()=>{const f=document.createDocumentFragment();f.append('text');const r=new Range();r.selectNodeContents(f);const h=document.createElement('div');document.body.append(h);h.attachShadow({mode:'open'}).append('text');const q=new Range();q.selectNodeContents(h.shadowRoot);q.getClientRects();return r.getClientRects().length})()");
    assert_eq!(rects, "0");
    println!("findings ok");
}

fn svg(body: &str) -> String {
    let body = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 640 640">{body}</svg>"#
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
