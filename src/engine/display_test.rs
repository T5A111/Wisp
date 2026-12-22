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
