//! Daily features: sound of tabs, bookmarks and history in the settings, continuing
//! with the last tabs and links from other programs.
use super::login::{Browser, page, serve};
use super::settings::{exists, press, push, section, setting, write};
use super::*;
use crate::browser::storage::Bookmark;
use crate::ui::layout::Theme;
use crate::ui::settings::{BOOKMARKS, HISTORY};
use egui::Id;

/// The loudest sound of this process that reaches Windows.
fn peak(b: &mut Browser) -> f32 {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/peak.ps1");
    let mut child = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
        .args(["-Process", &std::process::id().to_string()])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    b.wait("measuring", |_| child.try_wait().unwrap().is_some());
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim().parse().unwrap_or_else(|_| panic!("{text}"))
}

/// A quiet tone of ten seconds, as part of an address.
fn tone() -> String {
    let rate = 8000u32;
    let samples = (0..rate * 10).flat_map(|i| {
        let wave = (i as f32 * 440. * std::f32::consts::TAU / rate as f32).sin();
        ((wave * 600.) as i16).to_le_bytes()
    });
    let samples: Vec<u8> = samples.collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + samples.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    wav.iter().map(|byte| format!("%{byte:02x}")).collect()
}

#[test]
#[ignore = "requires a Windows desktop with sound: sound of tabs"]
fn tab_sound() {
    let body = format!(
        "<script>const $=id=>document.getElementById(id)</script><audio id=a loop src='data:audio/wav,{}'></audio>\
<script>const c=new AudioContext(),o=c.createOscillator(),g=c.createGain();g.gain.value=.02;o.connect(g).connect(c.destination)</script>",
        tone()
    );
    let port = serve(move |_, _| page("Sound", &body));
    let mut b = Browser::open(&format!("http://localhost:{port}/"));
    b.title("Sound");
    // The title is there before the rest of the page.
    b.expect("typeof o", "object");
    // Tests make no sound, unless `WISP_TEST_SOUND` is set.
    let real = std::env::var_os("WISP_TEST_SOUND").is_some();
    let heard = |loud: f32| if real { loud > 0.005 } else { loud < 0.0005 };
    let tab = b.host().tabs.active;
    let audible = |h: &ServoHost| h.tabs.items.iter().any(|t| t.id == tab && t.audible);
    assert!(!audible(b.host()));
    b.run("$('a').play()");
    b.wait("sound", audible);
    let loud = peak(&mut b);
    println!("playing {loud}");
    capture_overlay(b.host(), "tab-sound");
    // The button in the tab.
    press(b.host(), Id::unique(("tab-sound", tab)));
    assert!(b.host().tabs.current().muted);
    let silent = peak(&mut b);
    println!("silenced {silent}");
    capture_overlay(b.host(), "tab-muted");
    assert!(heard(loud) && silent < 0.0005, "{loud} {silent}");
    // The page notices nothing and goes on.
    assert_eq!(
        b.js("$('a').muted+','+$('a').volume+','+$('a').paused"),
        "false,1,false"
    );
    // It cannot turn the sound on again, not with a new player either.
    b.run("$('a').muted=true;$('a').muted=false;const n=$('a').cloneNode();document.body.append(n);n.play();c.resume();o.start()");
    let silent = peak(&mut b);
    println!("silenced, more sources {silent}");
    assert!(silent < 0.0005, "{silent}");
    b.host().action(Action::Mute(tab));
    let loud = peak(&mut b);
    println!("on again {loud}");
    assert!(heard(loud));
    // A page that mutes itself makes no sound.
    b.run("document.querySelectorAll('audio').forEach(a=>a.muted=true)");
    b.wait("muted by the page", |h| !audible(h));
    b.run("document.querySelectorAll('audio').forEach(a=>a.muted=false)");
    b.wait("not muted", audible);
    // Playing goes on in the background, where the tab shows it in the rail too.
    b.host().action(Action::New);
    assert!(audible(b.host()));
    let h = b.host();
    h.chrome.layout.sidebar = crate::ui::layout::Sidebar::Rail;
    capture_overlay(h, "tab-sound-rail");
    h.chrome.layout.horizontal = true;
    capture_overlay(h, "tab-sound-top");
    h.action(Action::Select(tab));
    b.run("document.querySelectorAll('audio').forEach(a=>a.pause())");
    b.wait("silence", |h| !audible(h));
    b.run("$('a').play()");
    b.wait("sound", audible);
    b.host().action(Action::Go(
        Url::parse("data:text/html,<title>next</title>").unwrap(),
    ));
    b.title("next");
    b.wait("the next page is silent", |h| !audible(h));
}

fn mark(h: &ServoHost, url: &str) -> Option<Bookmark> {
    let mut list = h.chrome.bookmarks.iter();
    list.find(|b| b.url.as_str() == url).cloned()
}

#[test]
#[ignore = "requires a Windows desktop: bookmarks, history and downloads in the settings"]
fn library_pages() {
    let browsers = tempfile::tempdir().unwrap();
    let chrome = browsers.path().join(r"Google\Chrome\User Data\Default");
    std::fs::create_dir_all(&chrome).unwrap();
    let many: Vec<_> = (0..2000)
        .map(|i| format!(r#"{{"type":"url","name":"頁面 {i}","url":"https://many.invalid/{i}"}}"#))
        .collect();
    let json = format!(
        r#"{{"roots":{{"bookmark_bar":{{"type":"folder","name":"Bar","children":[
{{"type":"url","name":"新聞","url":"https://news.invalid/"}},
{{"type":"folder","name":"工作","children":[{{"type":"url","name":"郵件","url":"https://mail.invalid/"}}]}},
{{"type":"folder","name":"很多","children":[{}]}}]}},
"other":{{"type":"folder","name":"Other","children":[]}}}}}}"#,
        many.join(",")
    );
    std::fs::write(chrome.join("Bookmarks"), json).unwrap();
    // SAFETY: This test has a process of its own, and no other thread runs yet.
    unsafe { std::env::set_var("WISP_TEST_BROWSERS", browsers.path()) };

    let mut b = Browser::open("data:text/html,<title>first</title>first");
    b.title("first");
    let _ = b
        .host()
        .window
        .request_inner_size(LogicalSize::new(1280, 800));
    b.wait("resize", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 1280.
    });
    let h = b.host();
    h.chrome.layout.theme = Theme::Dark;
    h.action(Action::Section(BOOKMARKS));
    capture_overlay(h, "marks-empty");
    push(h, "import-0");
    b.wait("import", |h| h.chrome.bookmarks.len() == 2002);
    let h = b.host();
    capture_overlay(h, "marks-dark");
    // Again: nothing is doubled.
    push(h, "import-0");
    b.wait("second import", |h| !h.chrome.settings.library.busy);
    let h = b.host();
    assert_eq!(h.chrome.bookmarks.len(), 2002);

    // Open a folder, here and in the sidebar. A long one draws only what is visible.
    let news = "https://news.invalid/";
    let mail = "https://mail.invalid/";
    let folder = mark(h, mail).unwrap().folder;
    press(h, Id::unique(("folder", folder.as_str())));
    h.draw();
    assert!(exists(h, Id::unique(("mark", mail))));
    let long = mark(h, "https://many.invalid/0").unwrap().folder;
    press(h, Id::unique(("folder", long.as_str())));
    let begin = Instant::now();
    for _ in 0..20 {
        h.draw();
    }
    println!("drawing 2002 bookmarks {:?}", begin.elapsed() / 20);
    capture_overlay(h, "marks-open");
    press(h, Id::unique(("folder", long.as_str())));

    // Change one.
    press(h, Id::unique(("mark", mail)).with(0usize));
    capture_overlay(h, "marks-edit");
    write(h, "mark-address", "ftp://wrong");
    push(h, "mark-save");
    assert!(mark(h, mail).is_some());
    write(h, "mark-title", "信箱");
    write(h, "mark-address", "mail2.invalid");
    push(h, "mark-save");
    let new = mark(h, "https://mail2.invalid/").unwrap();
    assert_eq!((new.title.as_str(), &new.folder), ("信箱", &folder));
    assert!(mark(h, mail).is_none());

    // Folders.
    press(h, Id::unique(("folder", folder.as_str())).with(0usize));
    write(h, "folder-name", "辦公");
    capture_overlay(h, "marks-rename");
    push(h, "folder-save");
    assert_eq!(mark(h, new.url.as_str()).unwrap().folder, "辦公");
    press(h, Id::unique(("folder", long.as_str())).with(1usize));
    assert_eq!(h.chrome.bookmarks.len(), 2002);
    push(h, "folder-delete");
    assert_eq!(h.chrome.bookmarks.len(), 2);

    // Delete one and take that back.
    press(h, Id::unique(("mark", news)).with(1usize));
    assert!(mark(h, news).is_none());
    capture_overlay(h, "marks-deleted");
    push(h, "mark-undo");
    assert_eq!(mark(h, news).unwrap().title, "新聞");
    write(h, "mark-search", "信箱");
    h.draw();
    capture_overlay(h, "marks-search");
    assert!(!exists(h, Id::unique(("mark", news))));
    // It opens in a new tab.
    let count = h.tabs.items.len();
    press(h, Id::unique(("mark", new.url.as_str())));
    assert_eq!(h.tabs.items.len(), count + 1);
    h.action(Action::CloseTab(h.tabs.active));

    // History, with more than is read at once.
    h.tabs.db.clear_history().unwrap();
    for i in 0..700 {
        let url = Url::parse(&format!("https://visit{}.invalid/{i}", i % 7)).unwrap();
        h.tabs.db.visit(&url, &format!("標題 {i}")).unwrap();
    }
    h.chrome.layout.theme = Theme::Light;
    h.action(Action::Section(HISTORY));
    capture_overlay(h, "visits-light");
    press(
        h,
        Id::unique(("visit", "https://visit6.invalid/699")).with(0usize),
    );
    let left = |h: &ServoHost, query: &str| h.tabs.db.history(query, 5000).unwrap().len();
    assert_eq!(left(h, ""), 699);
    write(h, "visit-search", "visit3");
    capture_overlay(h, "visits-search");
    push(h, "visits-found");
    assert_eq!(left(h, ""), 699);
    capture_overlay(h, "visits-ask");
    push(h, "found-delete");
    assert_eq!((left(h, "visit3"), left(h, "")), (0, 599));
    write(h, "visit-search", " ");
    push(h, "visits-clear");
    capture_overlay(h, "visits-ranges");
    push(h, "last-hour");
    assert_eq!(left(h, ""), 0);
    capture_overlay(h, "visits-empty");

    // The other new settings.
    section(h, 1);
    press(h, setting("啟動時").with(1usize));
    assert_eq!(h.tabs.db.option("startup"), Some(1));
    let place = browsers.path().join("下載");
    b.host().arrived(library::Outcome::Folder(place.clone()));
    let h = b.host();
    assert_eq!(h.tabs.downloads.place().unwrap(), place);
    assert_eq!(
        h.tabs.db.text_option("download_folder").unwrap(),
        place.to_str().unwrap()
    );
    capture_overlay(h, "settings-general");
    // The row is below the visible part, but the search finds it.
    write(h, "settings-search", "存放位置");
    press(h, setting("存放位置").with(2usize));
    assert_eq!(h.tabs.downloads.folder, None);
    section(h, 1);

    let _ = h.window.request_inner_size(LogicalSize::new(560, 520));
    b.wait("small", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 560.
    });
    let h = b.host();
    section(h, BOOKMARKS);
    capture_overlay(h, "marks-small");
    section(h, 9);
}

/// Each start is a process of its own, because the engine starts only once in one.
#[test]
#[ignore = "requires a Windows desktop: continue with the last tabs"]
fn last_tabs() {
    let page = |name: &str| format!("http://{name}.localhost:9/");
    let Ok(stage) = std::env::var("WISP_TEST_STAGE") else {
        let dir = tempfile::tempdir().unwrap();
        for stage in [
            "fill", "resume", "link", "once", "again", "not", "closed", "empty",
        ] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["last_tabs", "--ignored", "--nocapture"])
                .env("WISP_TEST_STAGE", stage)
                .env("WISP_TEST_DB_11B", dir.path().join("tabs.sqlite3"))
                .status()
                .unwrap();
            assert!(status.success(), "{stage}");
        }
        return;
    };
    let mut b = Browser::open(if stage == "link" {
        "data:text/html,<title>link</title>"
    } else {
        "wisp:home"
    });
    b.wait("start", |_| true);
    let urls = |h: &ServoHost| {
        let items = h.tabs.items.iter().filter(|t| !t.home);
        items.map(|t| t.url.to_string()).collect::<Vec<_>>()
    };
    let all = vec![page("a"), page("b"), page("c")];
    match stage.as_str() {
        "fill" => {
            let h = b.host();
            for url in &all {
                h.open_tab(Url::parse(url).unwrap(), false);
            }
            h.action(Action::Startup(true));
            let second = h.tabs.items.iter().find(|t| t.url.as_str() == all[1]);
            let second = second.unwrap().id;
            h.action(Action::Pin(second));
            h.action(Action::Select(second));
        }
        "resume" => {
            let h = b.host();
            assert!(!h.chrome.modal());
            assert_eq!(urls(h), [page("b"), page("a"), page("c")]);
            assert_eq!(h.tabs.items.len(), 3);
            assert!(h.tabs.current().url.as_str() == all[1] && h.tabs.current().pinned);
            assert!(h.tabs.items[1].hibernated() && h.tabs.items[2].hibernated());
            h.draw();
            capture_overlay(h, "last-tabs");
        }
        "link" => {
            b.title("link");
            let h = b.host();
            assert_eq!(h.tabs.items.len(), 4);
            assert_eq!(h.tabs.current().url.scheme(), "data");
        }
        // Without the setting, the tabs only come back after a restart from Wisp.
        "once" => {
            let h = b.host();
            assert_eq!(urls(h).len(), 3);
            h.action(Action::Startup(false));
            assert!(h.action(Action::Restart));
            println!("{stage} ok");
            return;
        }
        "again" => {
            let h = b.host();
            assert_eq!(urls(h).len(), 3);
            assert!(!h.chrome.modal());
        }
        "not" => {
            let h = b.host();
            assert!(urls(h).is_empty() && !h.chrome.modal());
            for url in &all {
                h.open_tab(Url::parse(url).unwrap(), false);
            }
            h.action(Action::Startup(true));
        }
        "closed" => {
            // Closing the last tab means that nothing is left to continue with.
            let h = b.host();
            assert_eq!(urls(h).len(), 3);
            while h.tabs.items.len() > 1 {
                h.action(Action::CloseTab(h.tabs.active));
            }
            assert!(h.action(Action::CloseTab(h.tabs.active)));
            println!("{stage} ok");
            return;
        }
        _ => {
            let h = b.host();
            assert!(urls(h).is_empty() && h.tabs.current().home && !h.chrome.modal());
        }
    }
    assert!(b.host().action(Action::Close));
    println!("{stage} ok");
}

#[test]
#[ignore = "requires a Windows desktop: links from other programs"]
fn links_from_outside() {
    use crate::browser::inbox::{deliver, listen};
    let mut b = Browser::open("data:text/html,<title>first</title>first");
    b.title("first");
    let proxy = b.host().delegate.waker.proxy.clone();
    listen(&b.host().tabs.runtime, proxy).unwrap();
    let send = |url: Option<&str>| {
        let url = url.map(|url| Url::parse(url).unwrap());
        std::thread::spawn(move || deliver(std::process::id(), url.as_ref()))
    };
    for (i, url) in ["http://a.localhost:9/?x=1&y=%22", "http://b.localhost:9/"]
        .into_iter()
        .enumerate()
    {
        let sent = send(Some(url));
        b.wait("link", |_| sent.is_finished());
        assert!(sent.join().unwrap());
        let tabs = &b.host().tabs;
        assert_eq!(
            (tabs.items.len(), tabs.current().url.as_str()),
            (i + 2, url)
        );
    }
    // Anything else only shows the window.
    for url in [
        None,
        Some("file:///C:/Windows/win.ini"),
        Some("data:text/html,a"),
    ] {
        let sent = send(url);
        b.wait("nothing to open", |_| sent.is_finished());
        assert!(sent.join().unwrap());
        assert_eq!(b.host().tabs.items.len(), 3);
    }
    // Many at once all arrive.
    let many: Vec<_> = (0..12)
        .map(|i| send(Some(&format!("http://c{i}.localhost:9/"))))
        .collect();
    b.wait("many links", |_| many.iter().all(|sent| sent.is_finished()));
    assert!(many.into_iter().all(|sent| sent.join().unwrap()));
    assert_eq!(b.host().tabs.items.len(), 15);
    // There is no window behind this number.
    assert!(!deliver(4, None));
}

/// Sends two megabytes slowly, from any position.
fn slow_file() -> (u16, Vec<u8>) {
    use std::io::{Read, Write};
    let content: Vec<u8> = (0..2_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let source = content.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let source = source.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let from = head.split("range: bytes=").nth(1);
                let from = from.and_then(|rest| rest.split('-').next()?.parse::<usize>().ok());
                let (status, extra) = match from {
                    Some(at) => (
                        "206 Partial Content",
                        format!("Content-Range: bytes {at}-1999999/2000000\r\n"),
                    ),
                    None => ("200 OK", String::new()),
                };
                let rest = &source[from.unwrap_or(0)..];
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\n\
ETag: \"one\"\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let _ = stream.write_all(head.as_bytes());
                for part in rest.chunks(50_000) {
                    if stream.write_all(part).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(60));
                }
            });
        }
    });
    (port, content)
}

#[test]
#[ignore = "requires a Windows desktop: pausing a download"]
fn paused_download() {
    use crate::browser::downloads::State;
    let folder = tempfile::tempdir().unwrap();
    // SAFETY: This test has a process of its own, and no other thread runs yet.
    unsafe { std::env::set_var("WISP_TEST_DOWNLOADS", folder.path()) };
    let (port, content) = slow_file();
    // The page's own download, which has the cookies of the page.
    let port_page = serve(|_, _| page("Files", "files"));
    let mut b = Browser::open(&format!("http://localhost:{port_page}/"));
    b.title("Files");
    let url = Url::parse(&format!("http://localhost:{port}/large.bin")).unwrap();
    b.host().action(Action::Download(url));
    let state = |h: &ServoHost| h.tabs.downloads.jobs.last().map(|job| job.state());
    b.wait("progress", |h| {
        h.window.request_redraw();
        matches!(state(h), Some(State::Running(200_000.., _)))
    });
    capture_overlay(b.host(), "download-running");
    b.host().tabs.downloads.jobs[0].pause();
    b.wait("paused", |h| matches!(state(h), Some(State::Paused(..))));
    let Some(State::Paused(before, total, _)) = state(b.host()) else {
        panic!()
    };
    assert_eq!(total, Some(2_000_000));
    capture_overlay(b.host(), "download-paused");
    let begin = Instant::now();
    b.wait("nothing happens", |_| begin.elapsed().as_millis() > 700);
    assert!(matches!(state(b.host()), Some(State::Paused(now, ..)) if now == before));
    b.host().tabs.downloads.jobs[0].resume();
    b.wait("done", |h| matches!(state(h), Some(State::Done(_))));
    let Some(State::Done(path)) = state(b.host()) else {
        panic!()
    };
    assert!(std::fs::read(path).unwrap() == content);
}

#[test]
#[ignore = "requires a Windows desktop: keep what is wrong with a page"]
fn site_report() {
    let root = tempfile::tempdir().unwrap();
    // SAFETY: Set before other threads start.
    unsafe { std::env::set_var("WISP_TEST_USERS", root.path()) };
    let port = serve(|line, _| match line {
        "GET /" => page(
            "Broken",
            "<body style='background:#c63'><img src=/none.png><script>console.log('quiet');console.warn('careful');\
             setTimeout(()=>missing())</script>",
        ),
        "GET /hang" => page(
            "Hang",
            "<script>setTimeout(()=>{console.warn('begins');for(;;);},300)</script>",
        ),
        _ => "HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    });
    let mut b = Browser::open(&format!("http://localhost:{port}/"));
    b.title("Broken");
    b.expect("document.readyState", "complete");
    let at = egui::pos2(12., 40.);
    b.host().action(Action::Menu(at));
    capture_overlay(b.host(), "report-menu");
    b.host().action(Action::Dismiss);
    let folder = root.path().join("Reports");
    let report = |b: &mut Browser, count: usize| {
        b.host().chrome.note = None;
        b.host().action(Action::Report);
        b.wait("the report", |h| h.chrome.note.is_some());
        let mut list: Vec<_> = folder
            .read_dir()
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        list.sort();
        assert_eq!(list.len(), count);
        let last = list.pop().unwrap();
        let picture = image::open(last.join("page.png")).unwrap().into_rgb8();
        (
            std::fs::read_to_string(last.join("report.txt")).unwrap(),
            picture,
        )
    };
    let (text, picture) = report(&mut b, 1);
    println!("{text}");
    for part in [
        "title: Broken",
        "state: complete",
        "image without picture",
        "careful",
        "missing",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains("quiet"));
    let middle = picture.get_pixel(picture.width() / 2, picture.height() / 2);
    assert_eq!(middle.0, [0xcc, 0x66, 0x33]);
    capture_overlay(b.host(), "report-saved");
    // Errors of the page before are not in it. A page that hangs has a report too.
    let hang = Url::parse(&format!("http://localhost:{port}/hang")).unwrap();
    b.host().action(Action::Go(hang));
    b.title("Hang");
    // A sandboxed page may take more than a second to get there.
    b.wait("the loop", |h| {
        let page = h.view.id();
        h.delegate.troubles.list(page).iter().any(|t| t == "begins")
    });
    let (text, _) = report(&mut b, 2);
    assert!(
        text.contains("does not answer") && !text.contains("careful"),
        "{text}"
    );
    b.host().action(Action::Section(9));
    capture_overlay(b.host(), "report-settings");
}

#[test]
#[ignore = "requires a Windows desktop: pages that work together"]
fn pages_together() {
    let port = serve(|line, _| {
        if line == "GET /shared.js" {
            let script = "n=0;onconnect=e=>{let p=e.ports[0];\
                          p.onmessage=m=>p.postMessage(m.data+' '+ ++n);p.start()}";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{script}",
                script.len()
            )
        } else {
            page(
                "Room",
                "<script>got=[];c=new BroadcastChannel('c');c.onmessage=e=>got.push(e.data);\
                 addEventListener('storage',e=>got.push('storage '+e.newValue))</script>",
            )
        }
    });
    let url = format!("http://localhost:{port}/");
    let mut b = Browser::open(&url);
    b.title("Room");
    b.expect("got.length", "0");
    let first = b.host().tabs.active;
    b.host().open_tab(Url::parse(&url).unwrap(), false);
    b.title("Room");
    b.expect("got.length", "0");
    let second = b.host().tabs.active;
    b.run("c.postMessage('hello');localStorage.k='v'");
    b.host().action(Action::Select(first));
    b.expect("got.sort().join()", "hello,storage v");
    // One worker for both tabs.
    let ask = "said='';w=new SharedWorker('/shared.js');w.onerror=()=>said='error';\
               w.port.onmessage=e=>said=e.data;w.port.postMessage('ask')";
    b.run(ask);
    b.expect("said", "ask 1");
    b.host().action(Action::Select(second));
    b.run(ask);
    b.expect("said", "ask 2");
}

#[test]
#[ignore = "requires a Windows desktop: copies with their formats between two sites"]
fn copied_formats() {
    let port = serve(|line, _| match line {
        "GET /from" => page(
            "From",
            "<h2>Head</h2><ul><li>one <b>bold</b><li><a href='/x' onclick='bad()'>link</a></ul>\
             <p style='display:none'>hidden</p><p style='user-select:none'>button</p><script>1</script>\
             <table><tr><td colspan=2>cell &amp; more</table>",
        ),
        _ => page(
            "To",
            "<div id=e contenteditable>.</div><script>got='';onpaste=e=>{got=e.clipboardData.getData('text/html')\
             +'|'+e.clipboardData.getData('a/own')};oncopy=e=>{e.preventDefault();\
             e.clipboardData.setData('text/plain','p');e.clipboardData.setData('text/html','<i>p</i>');\
             e.clipboardData.setData('a/own','own')}</script>",
        ),
    });
    let mut b = Browser::open(&format!("http://localhost:{port}/from"));
    b.title("From");
    b.control("a", KeyCode::KeyA);
    b.control("c", KeyCode::KeyC);
    let copied = |text: &'static str| {
        move |_: &ServoHost| crate::engine::clipboard::MEMORY.with_borrow(|t| t.contains(text))
    };
    b.wait("copy", copied("cell & more"));
    // Another site is in another process if pages are sandboxed.
    let other = Url::parse(&format!("http://127.0.0.1:{port}/to")).unwrap();
    b.host().open_tab(other, false);
    b.title("To");
    let focus = "document.getElementById('e').focus();got=''";
    b.run(focus);
    b.control("v", KeyCode::KeyV);
    b.expect("got!=''", "true");
    let html = b.js("got");
    println!("{html}");
    for part in [
        "<h2>Head</h2>",
        "<li>one <b>bold</b>",
        "colspan=\"2\">cell &amp; more</td>",
    ] {
        assert!(html.contains(part), "{part}");
    }
    assert!(html.contains(&format!("<a href=\"http://localhost:{port}/x\">link</a>")));
    for part in ["hidden", "button", "script", "bad"] {
        assert!(!html.contains(part), "{part}");
    }
    // What an editor makes itself, in its own types.
    b.control("a", KeyCode::KeyA);
    b.control("c", KeyCode::KeyC);
    b.wait("own copy", |_| {
        crate::engine::clipboard::MEMORY.with_borrow(|t| t == "p")
    });
    b.run(focus);
    b.control("v", KeyCode::KeyV);
    b.expect("got", "<i>p</i>|own");
}

#[test]
#[ignore = "requires a Windows desktop: installs and runs a script of the user"]
fn user_scripts() {
    use crate::browser::scripts::Command;
    let root = tempfile::tempdir().unwrap();
    // SAFETY: Set before other threads start.
    unsafe { std::env::set_var("WISP_TEST_USERS", root.path()) };
    let port = serve(|line, _| match line {
        "GET /good.user.js" => {
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nConnection: close\r\n\r\n\
             // ==UserScript==\n// @name Good\n// @version 1.2\n// @match http://localhost/*\n\
             // @exclude *no*\n// @grant GM_addStyle\n// @grant GM_xmlhttpRequest\n\
             // @require /lib.js\n// ==/UserScript==\n\
             GM_addStyle('body{color:rgb(1, 2, 3)}');GM_setValue('n',GM_getValue('n',0)+1);\
             document.body.append('ran'+GM_getValue('n')+GM_info.script.name);return;"
                .into()
        }
        _ => page("Page", "<p id=p>text </p>"),
    });
    let url = |path: &str| Url::parse(&format!("http://localhost:{port}/{path}")).unwrap();
    let mut b = Browser::open(url("").as_str());
    b.title("Page");
    b.host().action(Action::Go(url("good.user.js")));
    b.wait("the offer", |h| h.chrome.settings.scripts.offer.is_some());
    capture_overlay(b.host(), "script-offer");
    assert!(b.host().chrome.settings.scripts.list.is_empty());
    b.host().action(Action::Scripts(Command::Install));
    assert_eq!(b.host().chrome.settings.scripts.list.len(), 1);
    capture_overlay(b.host(), "script-list");
    let text = "document.body.innerText.trim().replace(/\\s+/g,' ')";
    for (path, expected) in [
        ("", "text ran1Good"),
        ("no", "text"),
        ("yes", "text ran2Good"),
    ] {
        b.host().open_tab(url(path), false);
        b.title("Page");
        b.expect("document.readyState", "complete");
        b.expect(text, expected);
    }
    b.expect("getComputedStyle(document.body).color", "rgb(1, 2, 3)");
    b.host().action(Action::Scripts(Command::Toggle(0)));
    b.host().open_tab(url("off"), false);
    b.title("Page");
    b.expect("document.readyState", "complete");
    b.expect(text, "text");
    b.host().action(Action::Scripts(Command::Remove(0)));
    let left = root.path().join("Scripts").read_dir().unwrap().count();
    assert_eq!(left, 0);
}

/// The models are kept in target/translate, so only the first run needs the network.
#[test]
#[ignore = "requires a Windows desktop and once the network: translation of pages"]
fn translation() {
    let place = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/translate");
    // SAFETY: Set before other threads start.
    unsafe { std::env::set_var("WISP_TEST_TRANSLATE", &place) };
    let port = serve(|line, _| match line {
        "GET /simple" => page("简体", "<p id=p>这是一个<b>简单</b>的网页，没有问题。</p>"),
        "GET /japanese" => page(
            "日本語",
            "<html lang=ja><p id=p>新しいブラウザーが公開されました。とても速いです。</p>",
        ),
        _ => page(
            "Weather report",
            "<html lang=en><style>#far{margin-top:9000px}</style>\
             <h1 id=h>The weather is good today</h1>\
             <p id=p>We went to the <a id=a href=/x>new market</a> and bought some apples.</p>\
             <p id=n>Lonely words before <button id=b>Send the message</button></p>\
             <pre id=c>let code = keep(this);</pre><p id=t translate=no>Do not touch this text</p>\
             <input id=i placeholder='Search for books'>\
             <p id=far>This text is far below.</p><p id=o hidden>Hidden words are here.</p>",
        ),
    });
    let url = |path: &str| Url::parse(&format!("http://localhost:{port}/{path}")).unwrap();
    let mut b = Browser::open(url("").as_str());
    b.title("Weather report");
    b.expect("document.readyState", "complete");
    b.run("window.$=id=>document.getElementById(id);window.link=$('a');window.first=document.body.innerHTML");
    let han = |id: &str| format!("/^[^a-z]*\\p{{sc=Han}}[^a-z]*$/iu.test($('{id}').textContent)");
    let start = Instant::now();
    b.host().action(Action::Translate);
    b.expect_for(&han("h"), "true", 60);
    println!("first text {:?}", start.elapsed());
    for id in ["p", "n", "b"] {
        b.expect(&han(id), "true");
        println!("{}", b.js(&format!("$('{id}').innerHTML")));
    }
    b.expect(
        "/\\p{sc=Han}/u.test($('i').placeholder)&&/\\p{sc=Han}/u.test(document.title)",
        "true",
    );
    assert!(b.host().tabs.translated);
    // The link is the same element and still has words.
    assert_eq!(
        b.js("$('a')===link&&link.textContent.trim().length>1"),
        "true"
    );
    assert_eq!(
        b.js("$('c').textContent+$('t').textContent"),
        "let code = keep(this);Do not touch this text"
    );
    // What is far away or hidden waits until it is seen.
    assert_eq!(
        b.js("$('far').textContent+$('o').textContent"),
        "This text is far below.Hidden words are here."
    );
    b.run("$('o').hidden=false;const p=document.createElement('p');p.id='later';p.textContent='New words arrived.';$('h').after(p);scrollTo(0,9000)");
    for id in ["far", "o"] {
        b.expect(&han(id), "true");
    }
    b.run("scrollTo(0,0)");
    b.expect(&han("later"), "true");
    b.run("$('later').remove();$('o').hidden=true");
    b.host().action(Action::Translate);
    b.expect("document.title", "Weather report");
    b.expect(
        "(document.body.normalize(),document.body.innerHTML===first)",
        "true",
    );
    b.wait("the end", |h| !h.tabs.translated);

    for (path, id) in [
        ("simple", "這是一個<b>簡單</b>的網頁，沒有問題。"),
        ("japanese", ""),
    ] {
        b.host().open_tab(url(path), false);
        b.expect("location.pathname", &format!("/{path}"));
        b.expect("document.readyState", "complete");
        b.run("window.$=id=>document.getElementById(id);window.old=$('p').innerHTML");
        b.host().action(Action::Translate);
        b.expect_for("$('p').innerHTML!==old", "true", 60);
        println!("{}", b.js("$('p').innerHTML"));
        if !id.is_empty() {
            assert_eq!(b.js("$('p').innerHTML"), id);
        }
    }
    b.host().action(Action::Translate);
    b.host().open_settings();
    capture_overlay(b.host(), "translate-settings");
}

#[test]
#[ignore = "requires a Windows desktop: an address instead of a slow one"]
fn replaced_load() {
    let port = serve(|_, _| page("Quick", ""));
    // It accepts connections and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = format!("http://127.0.0.1:{}/", silent.local_addr().unwrap().port());
    let silent = Url::parse(&silent).unwrap();
    let quick = |name: &str| Url::parse(&format!("http://localhost:{port}/{name}")).unwrap();
    let shows = |b: &mut Browser, name: &str| {
        let url = quick(name);
        let begin = Instant::now();
        b.wait(name, |h| h.view.url().as_ref() == Some(&url));
        b.title("Quick");
        b.expect("location.pathname.slice(1)", name);
        println!("{name}: {:?}", begin.elapsed());
        assert!(begin.elapsed() < Duration::from_secs(8), "{name}");
    };
    let mut b = Browser::open(quick("first").as_str());
    shows(&mut b, "first");
    // While the page of another address still loads.
    b.host().action(Action::Go(silent.clone()));
    let begin = Instant::now();
    b.wait("the request", |_| {
        begin.elapsed() > Duration::from_millis(500)
    });
    b.host().action(Action::Go(quick("second")));
    shows(&mut b, "second");
    b.host().action(Action::Back);
    shows(&mut b, "first");
    // In a tab without any page yet, at once and later.
    for wait in [0, 5, 50, 500] {
        for (address, name) in [(silent.clone(), "third"), (quick("other"), "fourth")] {
            b.host().open_tab(address, false);
            let begin = Instant::now();
            b.wait("the tab", |_| {
                begin.elapsed() >= Duration::from_millis(wait)
            });
            b.host().action(Action::Go(quick(name)));
            shows(&mut b, name);
        }
    }
    // Only the last of several counts.
    for name in ["a", "b", "c", "last"] {
        b.host().action(Action::Go(quick(name)));
    }
    shows(&mut b, "last");
}

#[test]
#[ignore = "requires a Windows desktop: a page that stops working"]
fn crashed_page() {
    // SAFETY: Set before other threads start.
    unsafe { std::env::set_var("WISP_TEST_PANIC", "1") };
    let port = serve(|_, _| page("Fragile", "<script>ran=1</script>"));
    let mut b = Browser::open(&format!("http://localhost:{port}/"));
    b.title("Fragile");
    let first = b.host().tabs.active;
    let other = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    b.host().open_tab(other, true);
    b.title("Fragile");
    let second = b.host().tabs.active;
    b.host().action(Action::Select(first));
    // From the page itself, from a timer and from an answer to the browser.
    for script in [
        "document.title='wisp-test-panic'",
        "setTimeout(()=>{document.title='wisp-test-panic'})",
        "Promise.resolve().then(()=>{document.title='wisp-test-panic'})",
    ] {
        b.title("Fragile");
        let begin = Instant::now();
        b.run(script);
        b.title("網頁停止運作");
        assert!(begin.elapsed() < Duration::from_secs(2), "{script}");
        b.wait("the picture", |_| {
            begin.elapsed() > Duration::from_millis(800)
        });
        capture_overlay(b.host(), "crashed-page");
        b.run("window.$=id=>document.getElementById(id)");
        b.click("again");
        b.title("Fragile");
        b.expect("window.ran", "1");
    }
    // The button of the browser.
    b.run("document.title='wisp-test-panic'");
    b.title("網頁停止運作");
    b.host().action(Action::Reload);
    b.title("Fragile");
    b.expect("window.ran", "1");
    // The page of another site has a thread of its own.
    b.host().action(Action::Select(second));
    b.expect("document.title", "Fragile");
}
