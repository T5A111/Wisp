//! Phase 11C desktop acceptance: text entry, page dialogs and sign-in flows.
//! Two loopback origins stand in for a site and its identity provider.
use super::*;
use crate::engine::prompts::{Kind, Reply};
use libservo::JSValue;
use std::io::{Read, Write};
use std::net::TcpListener;

/// The window of a test is not on the main thread. With NVIDIA the driver may wait for
/// itself forever when that thread ends before the program. With `WISP_TEST_EXIT`, which
/// `scripts/desktop_tests.py` sets, both end together. Then only one test can run.
pub(super) fn end_with_program() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static FAILED: AtomicBool = AtomicBool::new(false);
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
            let failed = FAILED.load(Ordering::SeqCst);
            // SAFETY: The handle of the current process is always valid.
            unsafe { TerminateProcess(GetCurrentProcess(), if failed { 101 } else { 0 }) };
        }
    }
    thread_local!(static END: std::cell::Cell<Option<End>> = const { std::cell::Cell::new(None) });
    if std::env::var_os("WISP_TEST_EXIT").is_none()
        || END.replace(Some(End)).map(std::mem::forget).is_some()
    {
        return;
    }
    let test = std::thread::current().id();
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == test {
            FAILED.store(true, Ordering::SeqCst);
        }
        report(info);
    }));
}

pub(super) struct Browser {
    pub(super) events: EventLoop<Event>,
    pub(super) app: App,
}

impl Browser {
    pub(super) fn open(url: &str) -> Self {
        end_with_program();
        let events = EventLoop::<Event>::with_user_event()
            .with_any_thread(true)
            .build()
            .unwrap();
        let app = App {
            url: Url::parse(url).unwrap(),
            waker: Waker::new(events.create_proxy()),
            host: None,
            error: None,
        };
        Self { events, app }
    }
    pub(super) fn wait(&mut self, what: &str, ready: impl FnMut(&ServoHost) -> bool) {
        pump_until(&mut self.events, &mut self.app, what, ready);
        // A picture larger than what the window shows of it would be scaled, so blurred.
        if let Some(host) = &self.app.host
            && let (Ok(inner), Ok(outer)) =
                (host.window.inner_position(), host.window.outer_position())
            && !host.window.is_maximized()
            && host.window.is_minimized() != Some(true)
        {
            assert_eq!(
                inner.y + host.window.inner_size().height as i32,
                outer.y + host.window.outer_size().height as i32,
                "the content ends where the window does"
            );
        }
    }
    pub(super) fn title(&mut self, title: &str) {
        self.wait(title, |h| h.view.page_title().as_deref() == Some(title));
    }
    pub(super) fn host(&mut self) -> &mut ServoHost {
        self.app.host.as_mut().unwrap()
    }
    pub(super) fn run(&mut self, script: &str) {
        let text = script.to_owned();
        self.host().view.evaluate_javascript(script, move |result| {
            if let Err(error) = result {
                eprintln!("{text}: {error:?}");
            }
        });
    }
    pub(super) fn js(&mut self, script: &str) -> String {
        self.try_js(script)
            .unwrap_or_else(|other| panic!("{script}: {other}"))
    }
    fn try_js(&mut self, script: &str) -> Result<String, String> {
        let out = Rc::new(std::cell::RefCell::new(None));
        let sink = out.clone();
        self.host()
            .view
            .evaluate_javascript(format!("String({script})"), move |v| {
                sink.replace(Some(v));
            });
        self.wait(script, |_| out.borrow().is_some());
        match out.take().unwrap() {
            Ok(JSValue::String(s)) => Ok(s),
            other => Err(format!("{other:?}")),
        }
    }
    /// Poll page state instead of sleeping for a guessed duration.
    pub(super) fn expect(&mut self, script: &str, value: &str) {
        self.expect_for(script, value, 8);
    }
    pub(super) fn expect_for(&mut self, script: &str, value: &str, seconds: u64) {
        let start = Instant::now();
        loop {
            // While the page reloads there may be no answer.
            let now = self.try_js(script);
            if now.as_deref() == Ok(value) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(seconds),
                "{script}: {now:?}, expected {value:?}"
            );
        }
    }
    pub(super) fn key(&mut self, key: Key, code: KeyCode, modifiers: Modifiers) {
        for state in [KeyState::Down, KeyState::Up] {
            self.host()
                .input(InputEvent::Keyboard(KeyboardEvent::new_without_event(
                    state,
                    page_key(&key),
                    page_code(PhysicalKey::Code(code)),
                    Location::Standard,
                    modifiers,
                    false,
                    false,
                )));
        }
    }
    pub(super) fn letter(&mut self, text: &str, code: KeyCode) {
        self.key(Key::Character(text.into()), code, Modifiers::empty());
    }
    pub(super) fn control(&mut self, text: &str, code: KeyCode) {
        self.key(Key::Character(text.into()), code, Modifiers::CONTROL);
    }
    pub(super) fn ime(&mut self, event: winit::event::Ime) {
        self.host().handle(&WindowEvent::Ime(event));
    }
    pub(super) fn click(&mut self, id: &str) {
        let at = self.js(&format!(
            "(()=>{{const r=$('{id}').getBoundingClientRect();return (r.x+r.width/2)*devicePixelRatio+','+(r.y+r.height/2)*devicePixelRatio}})()"
        ));
        let (x, y) = at.split_once(',').unwrap();
        let at = DevicePoint::new(x.parse().unwrap(), y.parse().unwrap());
        self.host()
            .input(InputEvent::MouseMove(MouseMoveEvent::new(at.into())));
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            self.host()
                .input(InputEvent::MouseButton(MouseButtonEvent::new(
                    action,
                    ServoButton::Primary,
                    at.into(),
                )));
        }
    }
    pub(super) fn prompt(&mut self) {
        // Drawing is what opens the panel, as it does for a real window.
        self.wait("page request", |h| {
            h.window.request_redraw();
            h.chrome.prompting()
        });
    }
    pub(super) fn answer(&mut self, reply: Reply) {
        self.host().action(Action::Answer(reply));
        assert!(!self.host().chrome.prompting());
    }
}

#[test]
#[ignore = "Phase 11C desktop acceptance: keyboard, IME, clipboard and page dialogs"]
fn phase11c_input() {
    use winit::event::Ime;
    let html: String =
        url::form_urlencoded::byte_serialize(include_bytes!("../../tests/phase11c.html")).collect();
    let mut b = Browser::open(&format!(
        "data:text/html;charset=utf-8,{}",
        html.replace('+', "%20")
    ));
    b.title("11C-input");
    b.host().window.focus_window();

    // Words need spaces, and pages compare event.key with " ".
    b.run("$('note').focus()");
    b.wait("text focus", |h| h.delegate.ime.get().is_some());
    b.letter("a", KeyCode::KeyA);
    b.key(
        Key::Named(winit::keyboard::NamedKey::Space),
        KeyCode::Space,
        Modifiers::empty(),
    );
    b.letter("b", KeyCode::KeyB);
    b.expect("$('note').value", "a b");
    b.expect("log.join()", "space: ");

    // The event order winit reports for Windows Bopomofo input.
    b.run("log.length=0");
    // Windows may deny a new window the foreground, so claim it.
    b.wait("window focus", |h| {
        h.window.focus_window();
        h.focused_ime().is_some()
    });
    for event in [
        Ime::Enabled,
        Ime::Preedit("ㄓㄨㄥ".into(), Some((9, 9))),
        Ime::Preedit("中ㄨㄣˊ".into(), Some((9, 9))),
        Ime::Preedit("中文".into(), Some((6, 6))),
        Ime::Preedit(String::new(), None),
        Ime::Commit("中文".into()),
        Ime::Disabled,
    ] {
        b.ime(event);
    }
    b.expect("$('note').value", "a b中文");
    println!("11C composition {}", b.js("log.join()"));
    assert_eq!(
        b.js("log.filter(x=>x.startsWith('compositionstart')).length"),
        "1"
    );
    assert_eq!(b.js("log.at(-1)"), "compositionend:中文");
    // Cancelling must keep both the committed text and the focus.
    b.ime(Ime::Preedit("ㄅ".into(), Some((3, 3))));
    b.ime(Ime::Preedit(String::new(), None));
    b.ime(Ime::Disabled);
    b.expect("$('note').value", "a b中文");
    assert_eq!(b.js("document.activeElement.id"), "note");

    // Copy, cut and paste use the shared clipboard and web line endings.
    b.control("a", KeyCode::KeyA);
    b.control("c", KeyCode::KeyC);
    b.wait("copy", |_| {
        crate::engine::clipboard::MEMORY.with_borrow(|t| t == "a b中文")
    });
    crate::engine::clipboard::MEMORY.set("第一行\r\n第二行".into());
    b.control("v", KeyCode::KeyV);
    b.expect("$('note').value", "第一行\n第二行");
    b.control("a", KeyCode::KeyA);
    b.control("x", KeyCode::KeyX);
    b.expect("$('note').value", "");
    b.wait("cut", |_| {
        crate::engine::clipboard::MEMORY.with_borrow(|t| t == "第一行\r\n第二行")
    });

    // Segmented verification codes, typed and pasted.
    b.run("boxes[0].focus()");
    for (digit, code) in [
        ("4", KeyCode::Digit4),
        ("8", KeyCode::Digit8),
        ("1", KeyCode::Digit1),
        ("5", KeyCode::Digit5),
        ("1", KeyCode::Digit1),
        ("6", KeyCode::Digit6),
    ] {
        let filled = b.js("otp()").len() + 1;
        b.letter(digit, code);
        // Pages move the focus from an input event, before the next key.
        b.expect("otp().length", &filled.to_string());
        b.expect(
            "boxes.indexOf(document.activeElement)",
            &filled.min(5).to_string(),
        );
    }
    b.expect("otp()", "481516");
    b.run("boxes.forEach(x=>x.value='');boxes[0].focus()");
    crate::engine::clipboard::MEMORY.set("234200".into());
    b.control("v", KeyCode::KeyV);
    b.expect("otp()", "234200");

    // The dropdown reports disabled entries and fires one change event.
    b.run("log.length=0");
    b.click("country");
    b.prompt();
    capture_overlay(b.host(), "phase11c-select");
    let option = {
        let delegate = b.host().delegate.clone();
        let mut prompts = delegate.prompts.borrow_mut();
        let prompt = prompts.first(|_| true).unwrap();
        let Kind::Select { select, .. } = &prompt.kind else {
            panic!("not a dropdown")
        };
        assert_eq!(select.options().len(), 2);
        let libservo::SelectElementOptionOrOptgroup::Optgroup { options, .. } =
            &select.options()[1]
        else {
            panic!("missing group")
        };
        assert!(options[1].is_disabled);
        options[2].id
    };
    b.answer(Reply::Pick(option));
    b.expect("$('country').value+log.join()", "uschange:us");
    b.click("country");
    b.prompt();
    b.host().action(Action::Dismiss);
    assert_eq!(b.js("$('country').value+log.length"), "us1");

    // Dialogs block the page until answered, and return the user's choice.
    b.run("setTimeout(()=>{window.r=confirm('要繼續登入嗎？\\n第二行')},0)");
    b.prompt();
    capture_overlay(b.host(), "phase11c-confirm");
    b.answer(Reply::Accept);
    b.expect("window.r", "true");
    b.run("setTimeout(()=>{window.r=confirm('x')},0)");
    b.prompt();
    b.host().action(Action::Dismiss);
    b.expect("window.r", "false");
    b.run("setTimeout(()=>{window.r=prompt('驗證碼','12')},0)");
    b.prompt();
    capture_overlay(b.host(), "phase11c-prompt");
    if let Some(p) = b.host().delegate.prompts.borrow_mut().first(|_| true)
        && let Kind::Dialog { value, .. } = &mut p.kind
    {
        assert_eq!(value, "12");
        assert!(p.repeated);
        value.push('3');
    }
    b.answer(Reply::Accept);
    b.expect("window.r", "123");
    // A page in a loop can be silenced. Later calls return at once.
    b.run("setTimeout(()=>{for(let i=0;i<50;i++)alert(i);window.r='free'},0)");
    b.prompt();
    b.answer(Reply::Silence);
    b.expect("window.r", "free");

    // A dialog waits with its tab, and closing the tab releases it.
    let first = b.host().tabs.active;
    b.run("setTimeout(()=>{alert('late')},700)");
    let view = b.host().view.id();
    b.host().delegate.prompts.borrow_mut().new_document(view);
    b.host().action(Action::New);
    let start = Instant::now();
    b.wait("background dialog", |h| {
        h.window.request_redraw();
        assert!(!h.chrome.prompting());
        start.elapsed() > Duration::from_millis(1200)
    });
    b.host().action(Action::Select(first));
    b.prompt();
    b.host().action(Action::CloseTab(first));
    b.wait("closed", |h| !h.chrome.prompting() && live(h) == 1);
    rss("11C input");
}

pub(super) fn respond(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
pub(super) fn page(title: &str, body: &str) -> String {
    respond(
        "200 OK",
        "",
        &format!("<!doctype html><meta charset=utf-8><title>{title}</title>{body}"),
    )
}

/// Serve each connection on its own thread. `site` and `idp` are origins.
pub(super) fn serve(answer: impl Fn(&str, &str) -> String + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = std::sync::Arc::new(answer);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = answer.clone();
            std::thread::spawn(move || {
                let mut data = Vec::new();
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = stream.read(&mut buf) {
                    data.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&data);
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&data);
                let line = request.split(' ').take(2).collect::<Vec<_>>().join(" ");
                let _ = stream.write_all(answer(&line, &request).as_bytes());
            });
        }
    });
    port
}

fn stages(test: &str, stages: &[&str], envs: &[(&str, String)]) -> tempfile::TempDir {
    let profile = tempfile::tempdir().unwrap();
    for stage in stages {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([test, "--ignored", "--nocapture"])
            .env("WISP_TEST_STAGE_11C", stage)
            .env("WISP_TEST_PROFILE_7B", profile.path())
            .env("WISP_SLEEP_SECONDS", "1");
        for (key, value) in envs {
            command.env(key, value);
        }
        assert!(command.status().unwrap().success(), "11C stage {stage}");
    }
    profile
}

#[test]
#[ignore = "Phase 11C desktop acceptance: sign-in windows, redirects, HTTP auth and restart"]
fn phase11c_login() {
    let Ok(stage) = std::env::var("WISP_TEST_STAGE_11C") else {
        // "localhost" and "127.0.0.1" are different sites to the browser.
        let idp = serve(|line, _| match line {
            "GET /popup" => page(
                "IdP",
                "<script>window.finish=()=>{opener.postMessage('code-42','*');close()}</script>",
            ),
            _ if !line.contains("back=") => respond("404 Not Found", "", ""),
            _ => {
                let back = line.split_once("back=").unwrap().1;
                let back = url::form_urlencoded::parse(format!("u={back}").as_bytes())
                    .next()
                    .unwrap()
                    .1
                    .into_owned();
                respond("302 Found", &format!("Location: {back}?code=42\r\n"), "")
            }
        });
        let site = serve(move |line, request| {
            let host = request
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("host: ")
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            match line {
                "GET /" => page(
                    "Site",
                    &format!(
                        "<script>addEventListener('message',e=>{{if(e.origin==='http://localhost:{idp}')document.title='Signed '+e.data}});window.login=()=>{{window.child=open('http://localhost:{idp}/popup','login','width=500,height=600')}}</script>"
                    ),
                ),
                "GET /start" => respond(
                    "302 Found",
                    &format!(
                        "Location: http://localhost:{idp}/authorize?back=http%3A%2F%2F{}%2Fcallback\r\nSet-Cookie: state=s1; HttpOnly; SameSite=Lax; Path=/\r\n",
                        host.replace(':', "%3A")
                    ),
                    "",
                ),
                "GET /callback?code=42" => {
                    // The pending state cookie must survive the cross-site return.
                    assert!(request.contains("state=s1"), "{request}");
                    respond(
                        "302 Found",
                        "Location: /me\r\nSet-Cookie: sid=user7; HttpOnly; SameSite=Lax; Path=/; Max-Age=3600\r\nSet-Cookie: temp=1; Path=/\r\n",
                        "",
                    )
                }
                "GET /me" => page(
                    &format!(
                        "sid={} temp={}",
                        request.contains("sid=user7"),
                        request.contains("temp=1")
                    ),
                    "",
                ),
                "GET /form" => page(
                    "Form",
                    "<form method=post action=/submit><input name=user><input name=pass type=password><button id=go>登入</button></form>",
                ),
                "POST /submit" => {
                    let ok = request.ends_with("user=%E5%B0%8F%E6%98%8E&pass=p%26w");
                    respond("303 See Other", &format!("Location: /done-{ok}\r\n"), "")
                }
                "GET /done-true" => page("Posted", ""),
                "GET /basic" if request.contains("Basic dXNlcjpwYXNz") => page("Basic ok", ""),
                "GET /basic" => respond(
                    "401 Unauthorized",
                    "WWW-Authenticate: Basic realm=\"wisp\"\r\n",
                    "<title>Denied</title>",
                ),
                _ => respond("404 Not Found", "", "<title>Missing</title>"),
            }
        });
        stages(
            "phase11c_login",
            &["login", "restart"],
            &[("WISP_TEST_BASE_11C", format!("http://127.0.0.1:{site}"))],
        );
        return;
    };
    let base = std::env::var("WISP_TEST_BASE_11C").unwrap();
    if stage == "restart" {
        // Persistent sign-in returns, a session cookie does not.
        let mut b = Browser::open(&format!("{base}/me"));
        b.title("sid=true temp=false");
        return;
    }
    let mut b = Browser::open(&format!("{base}/"));
    b.title("Site");
    let site = b.host().tabs.active;
    // An unrelated tab checks that closing the popup selects its opener.
    b.host().action(Action::New);
    b.host().action(Action::Select(site));
    b.run("login()");
    b.title("IdP");
    let popup = b.host().tabs.active;
    assert_ne!(popup, site);
    b.wait("opener guard", |h| {
        h.tabs.items[h.tabs.index(site)].protected.as_deref() == Some("popup")
    });
    // Reading a code in another tab must not hibernate the sign-in window.
    let other = b.host().tabs.items[1].id;
    b.host().action(Action::Select(other));
    b.wait("popup guard", |h| {
        [site, popup].iter().all(|id| {
            let tab = &h.tabs.items[h.tabs.index(*id)];
            tab.live().is_some() && tab.protected.as_deref() == Some("popup")
        })
    });
    b.host().action(Action::Select(popup));
    b.run("finish()");
    b.title("Signed code-42");
    assert_eq!(b.host().tabs.active, site);
    b.host().action(Action::Select(other));
    b.wait("opener released", |h| {
        h.tabs.items[h.tabs.index(site)].hibernated()
    });
    b.host().action(Action::Select(site));
    b.title("Site");

    let go = |b: &mut Browser, path: &str| {
        b.host()
            .action(Action::Go(Url::parse(&format!("{base}{path}")).unwrap()));
    };
    go(&mut b, "/start");
    b.title("sid=true temp=true");
    go(&mut b, "/form");
    b.title("Form");
    b.run("document.querySelector('[name=user]').value='小明';document.querySelector('[name=pass]').value='p&w';document.querySelector('#go').click()");
    b.title("Posted");

    go(&mut b, "/basic");
    b.prompt();
    b.answer(Reply::Cancel);
    b.title("Denied");
    go(&mut b, "/basic");
    b.prompt();
    capture_overlay(b.host(), "phase11c-auth");
    if let Some(p) = b.host().delegate.prompts.borrow_mut().first(|_| true)
        && let Kind::Auth { user, password, .. } = &mut p.kind
    {
        user.push_str("user");
        password.push_str("pass");
    }
    b.answer(Reply::Accept);
    b.title("Basic ok");
    // Let the cookie store reach disk through a normal exit.
    b.host().action(Action::Close);
}

#[test]
#[ignore = "Phase 11C desktop acceptance: CacheStorage isolation, clearing and restart"]
fn phase11c_storage() {
    let Ok(stage) = std::env::var("WISP_TEST_STAGE_11C") else {
        let origin = || {
            format!(
                "http://127.0.0.1:{}",
                serve(|line, _| match line {
                    "GET /data" => respond("200 OK", "", "network"),
                    _ => page("Store", ""),
                })
            )
        };
        let profile = stages(
            "phase11c_storage",
            &["seed", "restart"],
            &[
                ("WISP_TEST_BASE_11C", origin()),
                ("WISP_TEST_OTHER_11C", origin()),
            ],
        );
        // Report what Servo leaves on disk without treating it as an API.
        let registry = profile.path().join("client-storage-v1").join("reg.sqlite");
        let bytes = std::fs::read(registry).unwrap_or_default();
        let has = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
        println!(
            "11C registry origin={} cache_name={}",
            has(b"127.0.0.1"),
            has(b"wisp-cache-name")
        );
        return;
    };
    let mut b = Browser::open(&std::env::var("WISP_TEST_BASE_11C").unwrap());
    b.title("Store");
    let check = |b: &mut Browser, script: &str, expected: &str| {
        b.run(&format!(
            "window.out='';(async()=>{{{script}}})().then(v=>out=String(JSON.stringify(v)),e=>out='error '+e)"
        ));
        b.expect("window.out", expected);
    };
    // Caches stay until the page deletes them.
    let kept = match stage.as_str() {
        "seed" => "[]",
        _ => r#"["wisp-cache-name"]"#,
    };
    check(&mut b, "return await caches.keys()", kept);
    b.expect("'serviceWorker' in navigator", "true");
    if stage == "seed" {
        // The usual cache-first loader reaches the network with any URL form.
        check(
            &mut b,
            "const c=await caches.open('wisp-cache-name');const hit=[await c.match('/data'),await c.match(new Request('/data')),await c.match(location.origin+'/data')];return [hit.every(x=>x===undefined),(await c.keys()).length,await(await fetch('/data')).text(),await caches.keys()]",
            r#"[true,0,"network",["wisp-cache-name"]]"#,
        );
        let first = b.host().tabs.active;
        let url = Url::parse(&std::env::var("WISP_TEST_OTHER_11C").unwrap()).unwrap();
        b.host().open_tab(url, false);
        b.title("Store");
        check(&mut b, "return await caches.keys()", "[]");
        b.host().action(Action::Select(first));
        check(
            &mut b,
            "return [await caches.delete('wisp-cache-name'),await caches.keys()]",
            "[true,[]]",
        );
        check(&mut b, "await caches.open('wisp-cache-name')", "undefined");
    }
    b.host().action(Action::Close);
}
