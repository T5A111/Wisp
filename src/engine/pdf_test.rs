//! Phase 14 desktop acceptance: PDF documents.
use super::login::{Browser, page, respond, serve};
use super::*;
use crate::browser::downloads::State;

/// Every page is a solid colour with its number on top.
pub(super) fn document(pages: usize) -> String {
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        format!(
            "<</Type/Pages/Count {pages}/Kids[{}]>>",
            (0..pages)
                .map(|i| format!("{} 0 R ", 4 + i * 2))
                .collect::<String>()
        ),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_owned(),
    ];
    for i in 0..pages {
        let color = ["1 0 0", "0 1 0", "0 0 1"][i % 3];
        let text = format!(
            "{color} rg 0 0 595 842 re f 0 g BT /F 60 Tf 60 720 Td (Page {}) Tj ET",
            i + 1
        );
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<</Font<</F 3 0 R>>>>/Contents {} 0 R>>",
            5 + i * 2
        ));
        objects.push(format!(
            "<</Length {}>>stream\n{text}\nendstream",
            text.len()
        ));
    }
    let mut out = "%PDF-1.4\n".to_owned();
    let mut offsets = String::new();
    for (i, object) in objects.iter().enumerate() {
        offsets += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = out.len();
    out + &format!(
        "xref\n0 {0}\n0000000000 65535 f \n{offsets}trailer\n<</Size {0}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n",
        objects.len() + 1
    )
}

fn send(headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Colour in the middle of a page, once it is drawn.
fn color(page: usize) -> String {
    format!(
        "(()=>{{const c=document.querySelectorAll('.page')[{page}]?.querySelector('canvas');return c?[...c.getContext('2d').getImageData(c.width/2,c.height/2,1,1).data].join():'none'}})()"
    )
}
const RED: &str = "255,0,0,255";
const DRAWN: &str = "document.querySelectorAll('canvas').length";

#[test]
#[ignore = "Phase 14 desktop acceptance: PDF viewer"]
fn phase14_pdf() {
    let port = serve(|line, _| match line {
        "GET /" => page(
            "Home",
            "<a id=a href='/a%20b.pdf'>a</a><a id=s download='own.pdf' href='/a%20b.pdf'>s</a>",
        ),
        "GET /a%20b.pdf" => send("", &document(40)),
        "GET /named" => send(
            "Content-Disposition: inline; filename=\"<i>x</i>.pdf\"\r\nContent-Security-Policy: default-src 'none'\r\n",
            &document(2),
        ),
        "GET /attached" => send("Content-Disposition: attachment; filename=t.pdf\r\n", "x"),
        "GET /locked.pdf" => send("", include_str!("../../tests/pdf/locked.pdf")),
        "GET /broken.pdf" => send("", "%PDF-1.4 nothing here"),
        "GET /denied.pdf" => send("X-Frame-Options: DENY\r\n", &document(1)),
        "GET /frame" => page(
            "Frame",
            "<iframe id=ok src='/named' width=600 height=300></iframe><iframe id=no src='/denied.pdf'></iframe>",
        ),
        _ => respond("404 Not Found", "", ""),
    });
    let base = format!("http://127.0.0.1:{port}");
    let mut b = Browser::open(&format!("{base}/"));
    b.title("Home");
    b.run("document.getElementById('a').click()");
    b.title("a b.pdf");
    let started = Instant::now();
    b.expect(&color(0), RED);
    println!("first page {:?}", started.elapsed());
    b.expect("document.querySelectorAll('.page').length", "40");
    b.expect("document.getElementById('count').textContent", "/ 40");
    b.expect("document.getElementById('note').hidden", "true");
    assert!(b.host().tabs.downloads.jobs.is_empty());
    b.wait("frame", |h| {
        h.window.request_redraw();
        true
    });
    capture_overlay(b.host(), "phase14-pdf");

    // Only pages near the screen hold pixels.
    b.run("scrollTo(0,document.documentElement.scrollHeight)");
    b.expect(&color(39), RED);
    b.expect(&color(0), "none");
    b.expect("document.getElementById('page').value>38", "true");
    let held: usize = b.js(DRAWN).parse().unwrap();
    assert!(held <= 6, "{held} pages");
    b.run("scrollTo(0,0)");
    b.expect(&color(0), RED);

    // Zoom keeps the picture sharp: pixels follow the size.
    b.run("document.getElementById('in').click()");
    b.expect(
        "(()=>{const p=document.querySelector('.page'),c=p.querySelector('canvas');return c&&Math.abs(c.width-p.clientWidth*devicePixelRatio)<=2})()",
        "true",
    );
    b.run("const p=document.getElementById('page');p.focus();p.value='5';p.dispatchEvent(new Event('change'))");
    b.expect(&color(4), "0,255,0,255");
    println!("pages ok");

    let folder = tempfile::tempdir().unwrap();
    // SAFETY: Only the download task reads this name, and none has started.
    unsafe { std::env::set_var("WISP_TEST_DOWNLOADS", folder.path()) };
    b.run("document.getElementById('save').click()");
    let saved = |b: &mut Browser, n: usize| {
        b.wait("saved", |h| {
            h.tabs.downloads.jobs.len() == n
                && matches!(h.tabs.downloads.jobs[n - 1].state(), State::Done(_))
        });
        let State::Done(path) = b.host().tabs.downloads.jobs[n - 1].state() else {
            unreachable!()
        };
        path
    };
    let path = saved(&mut b, 1);
    assert_eq!(path.file_name().unwrap(), "a b.pdf");
    assert_eq!(std::fs::read_to_string(path).unwrap(), document(40));
    println!("save ok");

    // Going back forgets the document, going forward fetches it again.
    b.host().action(Action::Dismiss);
    b.host().action(Action::Back);
    b.title("Home");
    b.wait("forgotten", |h| h.shelf.is_empty());
    b.host().action(Action::Forward);
    b.title("a b.pdf");
    b.run("scrollTo(0,9000)");
    b.wait("fetched again", |h| !h.shelf.is_empty());
    b.expect("document.querySelectorAll('.page').length", "40");
    b.expect(
        "(()=>{const i=document.getElementById('page').value-1;return !!document.querySelectorAll('.page')[i]?.querySelector('canvas')})()",
        "true",
    );
    println!("history ok");

    // A link that asks to save, and a response that must be saved.
    b.host().action(Action::Back);
    b.title("Home");
    b.run("document.getElementById('s').click()");
    assert_eq!(saved(&mut b, 2).file_name().unwrap(), "own.pdf");
    b.run("location.href='/attached'");
    assert_eq!(saved(&mut b, 3).file_name().unwrap(), "t.pdf");
    b.host().action(Action::Dismiss);
    println!("downloads ok");

    b.run("location.href='/named'");
    b.title("<i>x</i>.pdf");
    b.expect(&color(1), "0,255,0,255");
    b.run("location.href='/frame'");
    b.title("Frame");
    let framed = color(0).replace(
        "document.",
        "document.getElementById('ok').contentDocument.",
    );
    b.expect(&framed, RED);
    assert_eq!(
        b.js("!!document.getElementById('no').contentDocument?.getElementById('bar')"),
        "false"
    );
    println!("frames ok");

    b.run("location.href='/locked.pdf'");
    b.title("locked.pdf");
    b.expect("document.getElementById('lock').hidden", "false");
    let open = |key: &str| {
        format!(
            "document.getElementById('key').value='{key}';document.querySelector('form button').click()"
        )
    };
    b.run(&open("wrong"));
    b.expect(
        "document.getElementById('text').textContent.includes('不正確')",
        "true",
    );
    b.run(&open("wisp-test"));
    b.expect("document.querySelectorAll('.page').length", "1");
    b.expect(&color(0), "255,255,255,255");
    b.run("location.href='/broken.pdf'");
    b.title("broken.pdf");
    b.expect(
        "document.getElementById('text').textContent.includes('無法開啟')",
        "true",
    );
    println!("locked and broken ok");
    b.host().action(Action::New);
    let tab = b.host().tabs.items[0].id;
    b.host().action(Action::CloseTab(tab));
    b.wait("released", |h| {
        h.window.request_redraw();
        h.shelf.is_empty()
    });
}
