//! Phase 12 desktop acceptance: permissions, certificates, site data, private windows.
use super::login::{Browser, page, respond, serve};
use super::*;
use crate::browser::permissions::Feature;
use crate::engine::{clipboard::MEMORY, notify::SHOWN, prompts::Reply};
use std::io::{Read, Write};

const PAGE: &str = r#"<script>
window.log=[];window.first=Notification.permission;
const note=()=>Notification.requestPermission().then(x=>log.push(x));
const where=()=>navigator.geolocation.getCurrentPosition(p=>log.push(p.coords.latitude+','+p.coords.longitude),e=>log.push('code'+e.code));
const read=()=>navigator.clipboard.readText().then(t=>log.push('read:'+t),e=>log.push('refused'));
</script>"#;

pub(super) fn alone(b: &mut Browser) {
    let start = Instant::now();
    b.wait("no question", |h| {
        h.window.request_redraw();
        assert!(!h.chrome.prompting());
        start.elapsed() > Duration::from_millis(300)
    });
}

/// A server whose certificate no system trusts. It is valid for `localhost`.
pub(super) fn secure(answer: fn(&str) -> String) -> u16 {
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    let certificate = CertificateDer::from(&include_bytes!("../../tests/tls/cert.der")[..]);
    let key = PrivatePkcs8KeyDer::from(&include_bytes!("../../tests/tls/key.der")[..]);
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key.into())
        .unwrap();
    let config = std::sync::Arc::new(config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            std::thread::spawn(move || {
                let mut stream = rustls::StreamOwned::new(session, stream);
                let mut request = [0; 4096];
                if let Ok(n) = stream.read(&mut request) {
                    let request = String::from_utf8_lossy(&request[..n]);
                    let path = request.split(' ').nth(1).unwrap_or_default();
                    let _ = stream.write_all(answer(path).as_bytes());
                    let _ = stream.flush();
                }
            });
        }
    });
    port
}

#[test]
#[ignore = "Phase 12 desktop acceptance: site permissions"]
fn phase12_permissions() {
    let port = serve(|line, _| match line {
        "GET /" => page("Permissions", PAGE),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    let site = format!("http://127.0.0.1:{port}");
    b.title("Permissions");
    let stored = |b: &mut Browser, feature| b.host().tabs.permissions.get(&site, feature);

    assert_eq!(b.js("first"), "default");
    b.run("note()");
    b.prompt();
    capture_overlay(b.host(), "phase12-permission");
    b.answer(Reply::Accept);
    b.expect("log.join()", "granted");
    b.run("new Notification('標題',{body:'內容',tag:'t'})");
    b.wait("notification", |_| SHOWN.with_borrow(|n| n.len() == 1));
    SHOWN.with_borrow(|n| {
        assert_eq!((n[0].title.as_str(), n[0].body.as_str()), ("標題", "內容"));
        assert_eq!(n[0].site, site);
    });
    // The page sees the earlier permission as soon as it starts.
    b.host().view.reload();
    b.expect("window.first", "granted");
    assert_eq!(b.js("Notification.permission"), "granted");
    println!("notifications ok");

    // Removing it takes effect at once, and in the page after a reload.
    b.host()
        .action(Action::Forget(site.clone(), Feature::Notifications));
    capture_overlay(b.host(), "phase12-permission-list");
    b.host().action(Action::Dismiss);
    b.run("new Notification('late')");
    let start = Instant::now();
    b.wait("no notification", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    assert_eq!(SHOWN.with_borrow(Vec::len), 1);
    b.host().view.reload();
    b.expect("window.first", "default");
    b.run("note()");
    b.prompt();
    // The page goes on while the question is open.
    b.expect("log.length+1", "1");
    b.answer(Reply::Block);
    b.expect("log.join()", "denied");
    b.host().view.reload();
    b.expect("window.first+log.length", "default0");
    b.run("note()");
    b.expect("log.join()", "denied");
    assert_eq!(stored(&mut b, Feature::Notifications), Some(false));
    println!("removal and blocking ok");

    b.run("log.length=0;where()");
    b.prompt();
    b.host().action(Action::Dismiss);
    b.expect("log.join()", "code1");
    assert_eq!(stored(&mut b, Feature::Location), None);
    b.host().view.reload();
    b.expect("window.log&&log.length+''", "0");
    b.run("where()");
    b.prompt();
    b.answer(Reply::Accept);
    b.expect("log.join()", "25.03,121.56");
    b.run("log.length=0;where()");
    b.expect("log.join()", "25.03,121.56");
    b.run("log.length=0;window.w=navigator.geolocation.watchPosition(p=>log.push('w'))");
    b.expect("log.join()", "w");
    assert_eq!(b.host().delegate.location.watching(), 1);
    b.run("navigator.geolocation.clearWatch(w)");
    b.wait("watch ended", |h| h.delegate.location.watching() == 0);
    println!("location ok");

    b.run("log.length=0;navigator.clipboard.writeText('網頁').then(()=>log.push('written'))");
    b.expect("log.join()", "written");
    assert_eq!(MEMORY.take(), "網頁");
    MEMORY.set("秘密".into());
    b.run("log.length=0;read()");
    b.prompt();
    b.host().action(Action::Dismiss);
    // Servo reports a refusal as an empty clipboard.
    b.expect("log.join()", "read:");
    // Every read asks again, because a frame could be the one asking.
    for _ in 0..2 {
        b.run("log.length=0;read()");
        b.prompt();
        b.answer(Reply::Accept);
        b.expect("log.join()", "read:秘密");
    }
    assert_eq!(stored(&mut b, Feature::Clipboard), None);
    b.run("log.length=0;read()");
    b.prompt();
    b.answer(Reply::Block);
    // Servo reports a refusal as an empty clipboard.
    b.expect("log.join()", "read:");
    b.run("log.length=0;read()");
    // Servo reports a refusal as an empty clipboard.
    b.expect("log.join()", "read:");
    alone(&mut b);
    println!("clipboard ok");

    // Requests from a page in the background are refused without a question.
    b.host()
        .action(Action::Forget(site.clone(), Feature::Notifications));
    b.host().action(Action::Dismiss);
    b.host().view.reload();
    b.expect("window.first+(window.log&&log.length)", "default0");
    let first = b.host().tabs.active;
    b.run("setTimeout(note,300)");
    b.host().action(Action::New);
    alone(&mut b);
    alone(&mut b);
    b.host().action(Action::Select(first));
    b.expect("log.join()", "denied");
    assert_eq!(stored(&mut b, Feature::Notifications), None);
    alone(&mut b);
}

#[test]
#[ignore = "Phase 12 desktop acceptance: certificate errors"]
fn phase12_certificates() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = dir.path().join("hosts");
    // This name is in the HSTS preload list. It never leaves this computer.
    std::fs::write(&hosts, "127.0.0.1 accounts.google.com").unwrap();
    // SAFETY: This test runs alone in its process, before any other thread.
    unsafe { std::env::set_var("HOST_FILE", &hosts) };
    let port = secure(|_| page("Secure", "ok"));
    let mut b = Browser::open(&format!("https://localhost:{port}/"));
    b.title("連線不安全");
    println!(
        "reason {}",
        b.js("$('why').textContent+$('raw').textContent")
    );
    assert!(!net::connector::has_exception("localhost"));
    assert_eq!(b.js("$('allow').hidden"), "false");
    b.run("$('details').click()");
    capture_overlay(b.host(), "phase12-certificate");
    b.run("$('allow').click()");
    b.title("Secure");
    assert!(net::connector::has_exception("localhost"));
    capture_overlay(b.host(), "phase12-exception");
    println!("exception ok");

    // The same certificate on another host is a new problem.
    b.host()
        .view
        .load(Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap());
    b.title("連線不安全");
    assert!(!net::connector::has_exception("127.0.0.1"));
    // Sites that require secure connections offer no way around the warning.
    b.host()
        .view
        .load(Url::parse(&format!("https://accounts.google.com:{port}/")).unwrap());
    b.expect("location.host.split(':')[0]", "accounts.google.com");
    b.title("連線不安全");
    b.expect(
        "$('allow').hidden+''+$('bytes').textContent.length",
        "true0",
    );
    b.host()
        .view
        .load(Url::parse("http://127.0.0.1:1/").unwrap());
    b.title("無法開啟網頁");
}

#[test]
#[ignore = "Phase 12 desktop acceptance: site data and private windows"]
fn phase12_site_data() {
    const STAGE: &str = "WISP_TEST_STAGE_12";
    let answer = |line: &str, request: &str| match line {
        "GET /" => page(
            "Data",
            &format!(
                "<script>document.cookie='a=1; max-age=999'</script>{}",
                request.contains("a=1")
            ),
        ),
        "GET /etag" => respond("200 OK", "Cache-Control: max-age=999\r\n", "cached"),
        _ => respond("404 Not Found", "", ""),
    };
    let Ok(stage) = std::env::var(STAGE) else {
        let profile = tempfile::tempdir().unwrap();
        for stage in ["usual", "private"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["phase12_site_data", "--ignored", "--nocapture"])
                .env(STAGE, stage)
                .env("WISP_TEST_PROFILE_7B", profile.path())
                .status()
                .unwrap();
            assert!(status.success(), "{stage}");
        }
        return;
    };
    let private = stage == "private";
    // SAFETY: This process runs only this test, before any other thread.
    let lock = private.then(|| unsafe {
        std::env::remove_var("WISP_TEST_PROFILE_7B");
        crate::browser::private::enter()
    });
    let port = serve(answer);
    let url = format!("http://127.0.0.1:{port}/");
    let mut b = Browser::open(&url);
    b.title("Data");
    b.run("localStorage.setItem('k','needle-value');window.done=0;const r=indexedDB.open('d');r.onupgradeneeded=()=>r.result.createObjectStore('s').put('needle-value',1);r.onsuccess=()=>caches.open('names').then(c=>c.put('/x',new Response('needle-value'))).then(()=>{done=1},e=>{done=String(e)})");
    b.expect("window.done", "1");
    assert_eq!(b.js("localStorage.k+document.cookie"), "needle-valuea=1");
    if private {
        let folder = std::env::temp_dir();
        assert!(folder.parent().unwrap().ends_with("Wisp/Private"));
        assert!(b.host().tabs.db.list(true).unwrap().is_empty());
        b.wait("title badge", |h| {
            h.window.request_redraw();
            true
        });
        capture_overlay(b.host(), "phase12-private");
        // Another window's sweep must not remove a folder in use.
        crate::browser::private::sweep();
        assert!(folder.is_dir());
        let mut files = vec![folder.clone()];
        while let Some(path) = files.pop() {
            if let Ok(entries) = path.read_dir() {
                files.extend(entries.flatten().map(|e| e.path()));
            } else if let Ok(data) = std::fs::read(&path) {
                let found = data.windows(12).any(|w| w == b"needle-value");
                assert!(!found, "{path:?}");
            }
        }
        drop(b);
        crate::browser::private::leave(lock.unwrap());
        assert!(!folder.exists());
        println!("private window ok");
        return;
    }
    let names = |b: &mut Browser| -> Vec<String> {
        b.host().site_data().iter().map(|s| s.name()).collect()
    };
    assert_eq!(names(&mut b), ["127.0.0.1"]);
    let profile = b.host().profile.clone();
    let registry = || crate::browser::site_registry::sites(profile.as_deref());
    assert_eq!(registry(), ["127.0.0.1"]);
    b.run("fetch('/etag').then(r=>r.text()).then(()=>{done=2})");
    b.expect("window.done", "2");
    assert!(!b.host().servo.network_manager().cache_entries().is_empty());
    let tabs = &b.host().tabs;
    tabs.permissions.set(
        &tabs.db,
        "https://other.test",
        Feature::Location,
        Some(true),
    );
    b.host()
        .action(Action::RemoveData(Some("127.0.0.1".into())));
    assert!(registry().is_empty());
    assert!(names(&mut b).is_empty());
    assert!(b.host().servo.network_manager().cache_entries().is_empty());
    b.host().action(Action::Dismiss);
    assert_eq!(b.js("(localStorage.k??'gone')+document.cookie"), "gone");
    assert_eq!(b.host().tabs.permissions.list().len(), 1);
    b.host().action(Action::RemoveData(None));
    assert!(b.host().tabs.permissions.list().is_empty());
    println!("site data ok");
}

/// IndexedDB, caches and service workers, and a page that opens without its server.
#[test]
#[ignore = "requires desktop"]
fn offline_pages() {
    use std::sync::atomic::{AtomicU8, Ordering};
    const PORT: &str = "WISP_TEST_OFFLINE_PORT";
    let Ok(port) = std::env::var(PORT) else {
        let version = std::sync::Arc::new(AtomicU8::new(1));
        let state = version.clone();
        let port = serve(move |line, _| {
            let version = state.load(Ordering::Relaxed);
            if version == 0 {
                return String::new();
            }
            let script =
                |text: &str| respond("200 OK", "", text).replace("text/html", "text/javascript");
            match line {
                "GET /" => respond("200 OK", "", include_str!("offline_test.html")),
                "GET /idb" => respond("200 OK", "", include_str!("indexeddb_test.html")),
                "GET /sw.js" | "GET /sub/sw.js" => script(
                    &include_str!("offline_worker.js")
                        .replace("V = 'v1'", &format!("V = 'v{version}'")),
                ),
                "GET /imported.js" => script("self.imported='yes'"),
                "GET /throws.js" => script("throw Error('no')"),
                "GET /data.json" => {
                    respond("200 OK", "", "{\"a\":1}").replace("text/html", "application/json")
                }
                "GET /pass?next" => {
                    state.store(2, Ordering::Relaxed);
                    respond("200 OK", "", "")
                }
                "GET /pass" | "GET /other" => respond("200 OK", "", "from the network"),
                _ => respond("404 Not Found", "", ""),
            }
        });
        let profile = tempfile::tempdir().unwrap();
        for (stage, state) in [("first", 1), ("offline", 0), ("private", 1)] {
            version.store(state, Ordering::Relaxed);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["offline_pages", "--ignored", "--nocapture"])
                .env(PORT, port.to_string())
                .env("WISP_TEST_STAGE_12", stage)
                .env("WISP_TEST_PROFILE_7B", profile.path())
                .status()
                .unwrap();
            assert!(status.success(), "{stage}");
        }
        return;
    };
    let stage = std::env::var("WISP_TEST_STAGE_12").unwrap();
    // SAFETY: This process runs only this test, before any other thread.
    let lock = (stage == "private").then(|| unsafe {
        std::env::remove_var("WISP_TEST_PROFILE_7B");
        crate::browser::private::enter()
    });
    let url = format!("http://127.0.0.1:{port}/");
    let mut b = Browser::open(&url);
    let finish = |b: &mut Browser, count: usize| {
        b.wait("the page to finish", |h| {
            h.view
                .page_title()
                .is_some_and(|title| title.starts_with("END"))
        });
        let title = b.host().view.page_title().unwrap();
        println!("{title}");
        assert!(title.starts_with(&format!("END {count} ok")), "{title}");
    };
    if stage != "offline" {
        finish(&mut b, 12);
        b.run("location='/idb'");
        b.wait("the next page", |h| {
            !h.view
                .page_title()
                .is_some_and(|title| title.contains("END 12"))
        });
        finish(&mut b, 31);
        drop(b);
        lock.map(crate::browser::private::leave);
        return;
    }
    finish(&mut b, 1);
    b.host().action(Action::RemoveData(None));
    b.host().action(Action::Dismiss);
    b.run("window.left='';(async()=>{left=[(await navigator.serviceWorker.getRegistrations()).length,(await caches.keys()).length,(await indexedDB.databases()).length].join()})()");
    b.expect("left", "0,0,0");
    println!("offline ok");
}
