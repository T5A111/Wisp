//! Phase 14 desktop acceptance: printing to a file through the Windows printer.
use super::login::{Browser, page, respond, serve};
use super::pdf::document;
use super::*;
use crate::engine::{pdf::Sheets, print::TARGET};

const PAGE: &str = r#"<style>
body{margin:0;font:16px/24px sans-serif;background:#fff}
#bar{position:fixed;top:0;left:0;right:0;height:40px;background:rgb(255,0,0)}
#screen{height:100px;background:rgb(0,0,255)}
#paper{height:100px;background:rgb(0,255,0);display:none}
@media print{#paper{display:block}}
@media screen{#screen{outline:1px solid}}
</style><style media=print>#screen{display:none}</style>
<style media="print and (min-width:5000px)">#paper{display:none}</style>
<div id=bar>bar</div><div style="height:40px"></div><div id=paper>paper</div><div id=screen>screen</div>
<div id=lines></div><button id=go onclick="print()">print</button>
<iframe id=part srcdoc="<body style='margin:0;background:rgb(255,0,255)'>part" style="display:none"></iframe>
<script>
document.getElementById('lines').innerHTML=Array.from({length:110},(_,i)=>`<p style="margin:0;padding:3px 8px">line ${i+1}</p>`).join('');
window.seen=[];onbeforeprint=()=>seen.push('before');onafterprint=()=>seen.push('after');
</script>"#;

fn read(path: &std::path::Path) -> Sheets {
    let start = Instant::now();
    loop {
        // The printer writes the file after the document has ended.
        if let Ok(bytes) = std::fs::read(path)
            && bytes.windows(5).rev().take(64).any(|end| end == b"%%EOF")
            && let Ok(sheets) = Sheets::load(&bytes)
        {
            return sheets;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no printed file");
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Picture(u32, Vec<u8>);
impl Picture {
    fn new(sheets: &Sheets, page: usize, name: &str) -> Self {
        let (w, h, pixels) = sheets.draw(page, 800, 0).unwrap();
        libservo::RgbaImage::from_raw(w, h, pixels.clone())
            .unwrap()
            .save(format!("target/{name}.png"))
            .unwrap();
        Self(w, pixels)
    }
    /// Which of red, green and blue are strong at a place in 1/800 of the width.
    fn at(&self, x: u32, y: u32) -> [bool; 3] {
        let i = (y * self.0 + x) as usize * 4;
        [0, 1, 2].map(|c| self.1[i + c] > 128)
    }
}

fn target(name: &str) -> std::path::PathBuf {
    // The test may run with and without the sandbox at the same time.
    let name = format!("{}-{name}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&path);
    *TARGET.lock().unwrap() = Some(path.clone());
    path
}

fn printed(b: &mut Browser) {
    b.wait("printing", |h| h.print.is_some());
    b.wait("printed", |h| h.print.is_none());
    assert!(b.host().chrome.note.is_none(), "{:?}", b.host().chrome.note);
}

#[test]
#[ignore = "Phase 14 desktop acceptance: printing"]
fn phase14_print() {
    // The printer of Windows mixes up two documents that come at the same time.
    let turn = std::fs::File::create(std::env::temp_dir().join("wisp-print-test.lock")).unwrap();
    turn.lock().unwrap();
    let port = serve(|line, _| match line {
        "GET /" => page("Print", PAGE),
        "GET /doc.pdf" => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nConnection: close\r\n\r\n{}",
            document(3)
        ),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Print");
    let shape = "[innerWidth,innerHeight,devicePixelRatio,scrollY,document.documentElement.scrollHeight].join()";
    b.run("scrollTo(0,300)");
    b.expect("scrollY", "300");
    let before = b.js(shape);

    let path = target("phase14-page.pdf");
    let started = Instant::now();
    b.run("document.getElementById('go').click()");
    printed(&mut b);
    println!("page {:?}", started.elapsed());
    let sheets = read(&path);
    println!("{} sheets {:?}", sheets.sizes.len(), sheets.sizes[0]);
    assert_eq!(sheets.sizes.len(), 4);
    b.expect(shape, &before);
    assert_eq!(b.js("seen.join()"), "before,after");
    assert_eq!(
        b.js("getComputedStyle(document.getElementById('screen')).display"),
        "block"
    );
    let first = Picture::new(&sheets, 0, "phase14-page-1");
    assert_eq!(first.at(400, 50), [true, false, false], "fixed bar");
    assert_eq!(first.at(400, 150), [false, true, false], "print rules");
    let second = Picture::new(&sheets, 1, "phase14-page-2");
    assert_eq!(second.at(600, 50), [true, true, true], "bar only once");
    println!("page ok");

    // A hidden frame that the page fills and prints, as receipts do.
    let path = target("phase14-frame.pdf");
    b.run("document.getElementById('part').contentWindow.print()");
    printed(&mut b);
    let sheets = read(&path);
    assert_eq!(sheets.sizes.len(), 1);
    let frame = Picture::new(&sheets, 0, "phase14-frame");
    assert_eq!(frame.at(400, 300), [true, false, true]);
    assert_eq!(
        b.js("document.getElementById('part').getAttribute('style')"),
        "display: none;"
    );
    b.expect(shape, &before);
    println!("frame ok");

    // Cancelling gives the page back at once.
    target("phase14-none.pdf");
    b.host().action(Action::Print);
    b.wait("covered", |h| h.covered());
    capture_overlay(b.host(), "phase14-printing");
    b.host().action(Action::Dismiss);
    assert!(!b.host().covered());
    b.wait("stopped", |h| h.print.is_none());
    b.expect(shape, &before);
    println!("cancel ok");

    b.run("location.href='/doc.pdf'");
    b.title("doc.pdf");
    b.expect("document.querySelectorAll('.page').length", "3");
    let path = target("phase14-doc.pdf");
    b.run("document.getElementById('print').click()");
    printed(&mut b);
    let sheets = read(&path);
    assert_eq!(sheets.sizes.len(), 3);
    let page = Picture::new(&sheets, 1, "phase14-doc");
    assert_eq!(page.at(400, 600), [false, true, false]);
    target("phase14-doc.pdf");
    b.host().action(Action::Print);
    printed(&mut b);
    println!("document ok");
    // This also removes the files.
    for name in ["phase14-page.pdf", "phase14-frame.pdf", "phase14-doc.pdf"] {
        target(name);
    }
    *TARGET.lock().unwrap() = None;
}
