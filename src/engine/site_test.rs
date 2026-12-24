//! Phase 16: what people do every day, on public sites and with real input events.
//! `scripts/phase16.py` runs each task of `tests/phase16.tsv` in a process of its own.
use super::footprint::{threads, usage};
use super::login::Browser;
use super::*;
use crate::browser::downloads::State;
use winit::event::Ime;
use winit::keyboard::NamedKey;

type Step = Result<String, String>;

fn pump(b: &mut Browser, ms: u64) {
    let start = Instant::now();
    b.wait("time", |_| start.elapsed() > Duration::from_millis(ms));
}

/// The value of an expression, or nothing while the page is being replaced.
fn ask(b: &mut Browser, script: &str) -> String {
    let out = Rc::new(std::cell::RefCell::new(None));
    let sink = out.clone();
    let script = format!("(()=>{{try{{return String({script})}}catch(e){{return ''}}}})()");
    b.host().view.evaluate_javascript(script, move |v| {
        sink.replace(Some(v));
    });
    let start = Instant::now();
    b.wait("an answer", |_| {
        out.borrow().is_some() || start.elapsed() > Duration::from_secs(10)
    });
    match out.take() {
        Some(Ok(libservo::JSValue::String(text))) => text,
        _ => String::new(),
    }
}

/// Wait until the expression is true. A public site may also be slow or closed.
fn until_true(b: &mut Browser, what: &str, script: &str, seconds: u64) -> Result<(), String> {
    let start = Instant::now();
    while ask(b, script) != "true" {
        if start.elapsed() > Duration::from_secs(seconds) {
            let page = ask(
                b,
                "document.title+' | '+location.host+location.pathname+' | '+(document.body?.innerText||'').slice(0,160).replace(/\\s+/g,' ')",
            );
            return Err(format!("{what}: {page}"));
        }
        pump(b, 150);
    }
    Ok(())
}

/// Click in the middle of an element, as the user does.
fn click_on(b: &mut Browser, element: &str) -> Result<(), String> {
    until_true(b, element, &format!("!!({element})"), 20)?;
    let place = format!(
        "(e=>{{const r=e.getBoundingClientRect();if(r.bottom<0||r.top>innerHeight)e.scrollIntoView({{block:'center'}});const s=e.getBoundingClientRect();return [(s.x+s.width/2)*devicePixelRatio,(s.y+s.height/2)*devicePixelRatio].join()}})({element})"
    );
    // A page that is still loading may replace the element meanwhile.
    let start = Instant::now();
    let point = loop {
        let _ = ask(b, &place);
        pump(b, 300);
        let at = ask(b, &place);
        let point = at.split_once(',').and_then(|(x, y)| {
            let (x, y): (f32, f32) = (x.parse().ok()?, y.parse().ok()?);
            Some(DevicePoint::new(x, y))
        });
        match point {
            Some(point) => break point,
            None if start.elapsed() > Duration::from_secs(20) => {
                return Err(format!("no place for {element}: {at}"));
            }
            None => pump(b, 300),
        }
    };
    b.host()
        .input(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        b.host()
            .input(InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                ServoButton::Primary,
                point.into(),
            )));
    }
    pump(b, 200);
    Ok(())
}

fn write(b: &mut Browser, text: &str) {
    for c in text.chars() {
        b.letter(&c.to_string(), KeyCode::KeyA);
    }
}
fn press(b: &mut Browser, key: NamedKey, code: KeyCode) {
    b.key(Key::Named(key), code, Modifiers::empty());
}

/// A key like "ctrl+a", "shift+Home" or "Enter".
fn stroke(b: &mut Browser, keys: &str) {
    let mut modifiers = Modifiers::empty();
    let mut last = keys;
    while let Some((first, rest)) = last.split_once('+') {
        modifiers |= if first == "ctrl" {
            Modifiers::CONTROL
        } else {
            Modifiers::SHIFT
        };
        last = rest;
    }
    let named = match last {
        "Enter" => NamedKey::Enter,
        "Backspace" => NamedKey::Backspace,
        "Delete" => NamedKey::Delete,
        "Home" => NamedKey::Home,
        "End" => NamedKey::End,
        "Left" => NamedKey::ArrowLeft,
        "Right" => NamedKey::ArrowRight,
        "Up" => NamedKey::ArrowUp,
        "Down" => NamedKey::ArrowDown,
        "PageDown" => NamedKey::PageDown,
        "PageUp" => NamedKey::PageUp,
        "Space" => NamedKey::Space,
        _ => {
            b.key(Key::Character(last.into()), KeyCode::KeyA, modifiers);
            return;
        }
    };
    b.key(Key::Named(named), KeyCode::Enter, modifiers);
}

/// What an input method does: parts of the text, then all of it.
fn compose(b: &mut Browser, text: &str) {
    b.ime(Ime::Enabled);
    let ends = text.char_indices().map(|(at, c)| at + c.len_utf8());
    for end in ends {
        b.ime(Ime::Preedit(text[..end].into(), Some((end, end))));
    }
    b.ime(Ime::Preedit(String::new(), None));
    b.ime(Ime::Commit(text.into()));
}

/// Search with the box of the site itself.
fn search(b: &mut Browser, field: &str, text: &str, found: &str) -> Step {
    click_on(b, field)?;
    write(b, text);
    pump(b, 400);
    let typed = ask(
        b,
        "document.activeElement.value??document.activeElement.innerText",
    );
    if !typed.to_lowercase().contains(&text.to_lowercase()) {
        return Err(format!("typed {text:?}, the field has {typed:?}"));
    }
    press(b, NamedKey::Enter, KeyCode::Enter);
    until_true(b, "results", found, 20)?;
    Ok(ask(b, "document.title"))
}

fn log_in(b: &mut Browser) -> Step {
    click_on(b, "document.querySelector('#username')")?;
    write(b, "tomsmith");
    press(b, NamedKey::Tab, KeyCode::Tab);
    write(b, "SuperSecretPassword!");
    press(b, NamedKey::Enter, KeyCode::Enter);
    until_true(
        b,
        "signed in",
        "location.pathname==='/secure'&&document.body.innerText.includes('You logged into a secure area')",
        20,
    )?;
    // Another page and back again, still signed in.
    let url = Url::parse("https://the-internet.herokuapp.com/").unwrap();
    b.host().action(Action::Go(url));
    until_true(
        b,
        "home",
        "location.pathname==='/'&&document.links.length>20",
        20,
    )?;
    let url = Url::parse("https://the-internet.herokuapp.com/secure").unwrap();
    b.host().action(Action::Go(url));
    until_true(
        b,
        "still signed in",
        "location.pathname==='/secure'&&!!document.querySelector('a[href=\"/logout\"]')",
        20,
    )?;
    click_on(b, "document.querySelector('a[href=\"/logout\"]')")?;
    until_true(b, "signed out", "location.pathname==='/login'", 20)?;
    Ok("登入、換頁仍登入、登出".into())
}

fn editor(b: &mut Browser) -> Step {
    const TEXT: &str = "document.querySelector('.ProseMirror').innerText";
    click_on(b, "document.querySelector('.ProseMirror p')")?;
    b.control("a", KeyCode::KeyA);
    write(b, "abc ");
    let events = [
        Ime::Enabled,
        Ime::Preedit("ㄓㄨㄥ".into(), Some((9, 9))),
        Ime::Preedit("中文".into(), Some((6, 6))),
        Ime::Preedit(String::new(), None),
        Ime::Commit("中文".into()),
        Ime::Disabled,
    ];
    for event in events {
        b.ime(event);
    }
    press(b, NamedKey::Enter, KeyCode::Enter);
    write(b, "xy");
    press(b, NamedKey::Backspace, KeyCode::Backspace);
    pump(b, 500);
    let text = ask(b, TEXT);
    let lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    if lines != ["abc 中文", "x"] {
        return Err(format!("the editor has {text:?}"));
    }
    b.control("z", KeyCode::KeyZ);
    pump(b, 400);
    let undone = ask(b, TEXT);
    if undone == text {
        return Err("Ctrl+Z changed nothing".into());
    }
    Ok("英文、中文組字、換行、刪除、復原".into())
}

/// Editing in a plain `contenteditable`, and what is copied from a page.
fn typing(b: &mut Browser) -> Step {
    // Each step has keys, or text in quotes, then what to ask the page and its answer.
    const STEPS: [(&str, &str, &str); 34] = [
        ("Home", "caret()", "0:0"),
        ("'XY'", "caret()+text().slice(0,7)", "0:2XYfirst"),
        (
            "",
            "events.splice(0).join()",
            "beforeinput:insertText:X,input:insertText:X,beforeinput:insertText:Y,input:insertText:Y",
        ),
        ("Backspace Backspace", "text().slice(0,5)", "first"),
        ("End", "caret()", "0:18"),
        ("Down", "caret()", "1:6"),
        ("Down", "caret()", "2:0"),
        ("Down", "caret()", "3:13"),
        ("Up Up Up", "caret()", "0:18"),
        ("Home ctrl+Right", "caret()", "0:5"),
        ("shift+End", "caret()", "0:5..0:18"),
        (
            "Left shift+Down",
            "caret().split('..')[1].split(':')[0]",
            "1",
        ),
        ("ctrl+End", "caret()", "3:13"),
        ("ctrl+Home", "caret()", "0:0"),
        ("Down Down 'z'", "text().split('|')[2]", "z"),
        ("Enter 'ab c'", "text().split('|')[3]", "ab c"),
        ("ctrl+Backspace", "text().split('|')[3]", "ab&nbsp;"),
        (
            "Backspace Backspace Backspace",
            "text().split('|')[3]",
            "<br>",
        ),
        ("Enter", "text().split('|').slice(3,5).join()", "<br>,<br>"),
        (
            "Backspace Backspace Backspace",
            "text()",
            "first line of text|second|<br>|last <b>bold</b> end",
        ),
        ("ctrl+a", "caret()", "0:0..3:13"),
        ("ctrl+x", "text()", ""),
        (
            "ctrl+v",
            "a.innerText.replace(/\\n+/g,'/')",
            "first line of text/second/last bold end",
        ),
        ("", "a.children.length", "4"),
        (
            "shift+Enter 'q'",
            "a.lastChild.innerHTML.startsWith('last bold end<br>q')",
            "true",
        ),
        ("", "(refuse=true,events.length=0)", "0"),
        (
            "'n' Backspace Enter",
            "a.lastChild.innerHTML.startsWith('last bold end<br>q')&&events.length",
            "3",
        ),
        (
            "",
            "(refuse=false,narrow.focus(),getSelection().collapse(narrow.firstChild.firstChild,0),line())",
            "0",
        ),
        ("End 'E'", "narrow.innerText.indexOf('E')>9&&line()", "0"),
        ("Down", "line()", "1"),
        ("Home", "line()", "1"),
        ("Up", "line()", "0"),
        ("", "copied(t)", "a\t\tc\nd\te\tf"),
        ("", "copied(d)", "x\n\ny"),
    ];
    click_on(b, "a.children[0]")?;
    for (keys, script, wanted) in STEPS {
        let mut rest = keys;
        while !rest.is_empty() {
            let (first, next) = if let Some(quoted) = rest.strip_prefix('\'') {
                let (text, next) = quoted.split_once('\'').unwrap();
                write(b, text);
                ("", next)
            } else {
                rest.split_once(' ').unwrap_or((rest, ""))
            };
            if !first.is_empty() {
                stroke(b, first);
            }
            rest = next.trim_start();
        }
        pump(b, 150);
        let answer = ask(b, script);
        if answer != wanted {
            return Err(format!("{keys}: {script} is {answer:?}, not {wanted:?}"));
        }
    }
    Ok("輸入、游標、選取、剪貼、換行、取消輸入、複製表格".into())
}

fn upload(b: &mut Browser) -> Step {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wisp-測試.txt");
    std::fs::write(&file, "wisp").unwrap();
    until_true(
        b,
        "the form",
        "!!document.querySelector('#file-upload')",
        20,
    )?;
    let at = ask(
        b,
        "(r=>[(r.x+20)*devicePixelRatio,(r.y+8)*devicePixelRatio].join())(document.querySelector('#file-upload').getBoundingClientRect())",
    );
    let (x, y) = at.split_once(',').ok_or("no place")?;
    let h = b.host();
    h.cursor = DevicePoint::new(
        x.parse::<f32>().unwrap() + h.viewport.x as f32,
        y.parse::<f32>().unwrap() + h.viewport.y as f32,
    );
    h.drop_at_cursor(vec![file]);
    until_true(
        b,
        "the file is chosen",
        "document.querySelector('#file-upload').files.length===1",
        5,
    )?;
    click_on(b, "document.querySelector('#file-submit')")?;
    until_true(
        b,
        "uploaded",
        "document.querySelector('#uploaded-files')?.innerText.includes('wisp-')",
        25,
    )?;
    Ok(ask(
        b,
        "document.querySelector('#uploaded-files').innerText",
    ))
}

fn download(b: &mut Browser) -> Step {
    let url = Url::parse("https://proof.ovh.net/files/1Mb.dat").unwrap();
    until_true(b, "a page", "document.readyState==='complete'", 20)?;
    let link = format!("location.href='{url}'");
    b.run(&link);
    let start = Instant::now();
    b.wait("the download", |h| {
        let jobs = &h.tabs.downloads.jobs;
        let ended = |job: &crate::browser::downloads::Job| {
            matches!(job.state(), State::Done(_) | State::Failed(_))
        };
        jobs.first().is_some_and(|job| ended(job)) || start.elapsed() > Duration::from_secs(22)
    });
    match b.host().tabs.downloads.jobs.first().map(|job| job.state()) {
        Some(State::Done(path)) => {
            let size = std::fs::metadata(&path).unwrap().len();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (size == 1_048_576)
                .then(|| format!("{name}，{size} bytes"))
                .ok_or_else(|| format!("{name} has {size} bytes"))
        }
        other => Err(format!("{other:?}")),
    }
}

const VIDEO: &str = "(()=>{const all=r=>[...r.querySelectorAll('*')].flatMap(e=>e.localName==='video'?[e]:e.shadowRoot?all(e.shadowRoot):[]);return all(document).sort((a,b)=>b.clientWidth*b.clientHeight-a.clientWidth*a.clientHeight)[0]})()";

/// The picture must move on for ten seconds, and after a jump.
fn play(b: &mut Browser, start: &str) -> Step {
    until_true(b, "a player", &format!("!!{VIDEO}"), 30)?;
    pump(b, 2000);
    // A player may not be ready for the first click, or have started by itself before it.
    for _ in 0..5 {
        if start.is_empty() || ask(b, &format!("{VIDEO}.paused")) == "false" {
            break;
        }
        click_on(b, start)?;
        pump(b, 3000);
    }
    // Without a button of its own, the page is asked to play.
    if ask(b, &format!("{VIDEO}.paused")) == "true" {
        b.run(&format!("{VIDEO}.play()"));
    }
    let time = |b: &mut Browser| {
        ask(b, &format!("{VIDEO}.currentTime"))
            .parse::<f64>()
            .unwrap_or(0.)
    };
    let state = |b: &mut Browser| {
        ask(
            b,
            &format!(
                "(v=>[v.currentTime,v.duration,v.readyState,v.paused,v.error?.message,v.currentSrc.slice(0,60)].join(' '))({VIDEO})"
            ),
        )
    };
    until_true(
        b,
        "playing",
        &format!("{VIDEO}.currentTime>1&&{VIDEO}.videoWidth>0"),
        30,
    )
    .map_err(|e| format!("{e} [{}]", state(b)))?;
    let (clock, before) = (Instant::now(), time(b));
    pump(b, 10_000);
    let speed = (time(b) - before) / clock.elapsed().as_secs_f64();
    if !(0.9..1.1).contains(&speed) {
        return Err(format!("speed {speed:.2} [{}]", state(b)));
    }
    b.run(&format!("{VIDEO}.currentTime+=40"));
    let target = time(b).max(before + 40.) + 2.;
    until_true(
        b,
        "after a jump",
        &format!("{VIDEO}.currentTime>{target}"),
        25,
    )
    .map_err(|e| format!("{e} [{}]", state(b)))?;
    Ok(format!(
        "{}，速度 {speed:.2}，跳轉後繼續",
        ask(b, &format!("{VIDEO}.videoWidth+'x'+{VIDEO}.videoHeight"))
    ))
}

/// Look into a page: `WISP_SITE_STEPS` has lines of "milliseconds expression",
/// "@click element", "@type text", "@ime text" or "@key ctrl+a shift+Home".
fn look(b: &mut Browser) -> Step {
    for line in std::env::var("WISP_SITE_STEPS").unwrap().lines() {
        if let Some(element) = line.strip_prefix("@click ") {
            println!("LOOK click {:?}", click_on(b, element));
        } else if let Some(text) = line.strip_prefix("@type ") {
            write(b, text);
        } else if let Some(keys) = line.strip_prefix("@key ") {
            for key in keys.split(' ') {
                stroke(b, key);
            }
        } else if let Some(size) = line.strip_prefix("@size ") {
            let (width, height) = size.split_once(' ').unwrap();
            let size = LogicalSize::new(width.parse().unwrap(), height.parse::<u32>().unwrap());
            let _ = b.host().window.request_inner_size(size);
            pump(b, 700);
        } else if let Some(text) = line.strip_prefix("@ime ") {
            compose(b, text);
        } else if let Some((ms, script)) = line.split_once(' ') {
            pump(b, ms.parse().unwrap());
            println!("LOOK {}", ask(b, script));
        }
    }
    Ok(String::new())
}

/// Open a page and look at it once, for `scripts/sites.py`.
fn view(b: &mut Browser, id: &str) -> Step {
    let start = Instant::now();
    // Many sites never finish loading, so this is no error.
    while ask(b, "document.readyState") != "complete" && start.elapsed().as_secs() < 20 {
        pump(b, 200);
    }
    let loaded = start.elapsed().as_secs_f64();
    pump(b, 6000);
    let facts = ask(
        b,
        "JSON.stringify({title:document.title,url:location.href.slice(0,200),state:document.readyState,\
         text:(document.body?.innerText||'').replace(/\\s+/g,'').length,links:document.links.length,\
         images:document.images.length,broken:[...document.images].filter(i=>i.complete&&!i.naturalWidth&&i.currentSrc)\
         .map(i=>i.currentSrc.slice(0,120)).slice(0,5),size:innerWidth+'x'+innerHeight+'@'+devicePixelRatio})",
    );
    println!("FACTS {facts}");
    let h = b.host();
    for line in h.delegate.troubles.list(h.view.id()) {
        println!("TROUBLE {line}");
    }
    h.draw();
    let size = h.content.size();
    let rect = DeviceIntRect::from_origin_and_size(
        DeviceIntPoint::zero(),
        DeviceIntSize::new(size.width as i32, size.height as i32),
    );
    let picture = h.content.read_to_image(rect).ok_or("no picture")?;
    let folder = std::env::var("WISP_SITE_OUT").unwrap();
    let place = std::path::Path::new(&folder).join(format!("{id}-wisp.png"));
    picture.save(place).map_err(|e| e.to_string())?;
    if facts.is_empty() {
        return Err("the page does not answer".into());
    }
    Ok(format!("{loaded:.1} s"))
}

fn sleep(b: &mut Browser) -> Step {
    until_true(
        b,
        "the page",
        "document.readyState==='complete'&&document.documentElement.scrollHeight>innerHeight+1300",
        24,
    )?;
    b.run("scrollTo(0,1200)");
    pump(b, 1500);
    let before = ask(b, "Math.round(scrollY)");
    let tab = b.host().tabs.active;
    b.host().open_tab(
        Url::parse("data:text/html,<title>other</title>").unwrap(),
        false,
    );
    let start = Instant::now();
    b.wait("sleep", |h| {
        h.tabs.items[h.tabs.index(tab)].hibernated() || start.elapsed() > Duration::from_secs(20)
    });
    let tabs = &b.host().tabs;
    let item = &tabs.items[tabs.index(tab)];
    if !item.hibernated() {
        return Err(format!("stays awake: {:?}", item.protected));
    }
    b.host().action(Action::Select(tab));
    let start = Instant::now();
    until_true(b, "awake", &format!("Math.abs(scrollY-{before})<60"), 20)
        .map_err(|e| format!("{e}, before {before}, now {}", ask(b, "scrollY")))?;
    Ok(format!(
        "捲動位置 {before} 恢復，{:.1} 秒",
        start.elapsed().as_secs_f64()
    ))
}

fn restart(b: &mut Browser, stage: &str) -> Step {
    until_true(b, "GitHub", "document.cookie.includes('_octo=')", 24)?;
    let cookie = ask(b, "document.cookie.match(/_octo=([^;]*)/)[1]");
    let file = std::env::var("WISP_SITE_NOTE").unwrap();
    if stage == "first" {
        std::fs::write(file, cookie).unwrap();
        b.host().action(Action::Startup(true));
        return Ok("記下網站識別".into());
    }
    if std::fs::read_to_string(file).unwrap() != cookie {
        return Err("the cookie of the site is another one".into());
    }
    // This start had no address, so the page comes from the last session.
    Ok("分頁與網站 Cookie 都恢復".into())
}

/// What the heaps of Windows have given out, and what they hold for it, in MB.
fn heaps() -> [f64; 2] {
    use windows_sys::Win32::System::Memory::*;
    let mut all = [std::ptr::null_mut(); 64];
    let mut sum = [0; 2];
    // SAFETY: The list has room for 64 handles, and the heaps of the process stay.
    unsafe {
        let count = GetProcessHeaps(all.len() as u32, all.as_mut_ptr()) as usize;
        for heap in &all[..count.min(all.len())] {
            let mut info: HEAP_SUMMARY = std::mem::zeroed();
            info.cb = size_of::<HEAP_SUMMARY>() as u32;
            if HeapSummary(*heap, 0, &mut info) != 0 {
                sum[0] += info.cbAllocated;
                sum[1] += info.cbCommitted;
            }
        }
    }
    sum.map(|bytes| bytes as f64 / 1048576.)
}

/// Print where the memory is, as Servo knows it.
fn paths(b: &mut Browser) {
    let (tx, rx) = std::sync::mpsc::channel::<libservo::profile_traits::mem::MemoryReportResult>();
    let callback = servo_base::generic_channel::GenericCallback::new(move |result| {
        if let Ok(report) = result {
            let _ = tx.send(report);
        }
    });
    b.host().servo.create_memory_report(callback.unwrap());
    let mut report = None;
    let begin = Instant::now();
    b.wait("the report", |_| {
        report = rx.try_recv().ok();
        report.is_some() || begin.elapsed() > Duration::from_secs(20)
    });
    let mut paths = std::collections::HashMap::<String, usize>::new();
    if let Some(report) = report {
        for item in report.results.iter().flat_map(|process| &process.reports) {
            for depth in 1..=item.path.len().min(5) {
                *paths.entry(item.path[..depth].join("/")).or_default() += item.size;
            }
        }
    }
    let mut paths: Vec<_> = paths.into_iter().collect();
    paths.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    for (path, size) in paths.iter().take(28) {
        println!("PATH {:6.1} {path}", *size as f64 / 1048576.);
    }
}

/// Close and reload pages whose script never ends. No thread may keep running.
fn endless(b: &mut Browser) -> Step {
    const PAGES: [&str; 3] = [
        "setTimeout(()=>{for(;;);},600)",
        "setTimeout(()=>{const f=()=>Promise.resolve().then(f);f()},600)",
        "setTimeout(()=>{let a=[];for(;;){a.push({});if(a.length>1e5)a=[]}},600)",
    ];
    let page = |script: &str| {
        let text = format!("data:text/html,<title>endless</title><script>{script}</script>");
        Url::parse(&text).unwrap()
    };
    let busy = |b: &mut Browser| {
        let before = threads();
        pump(b, 1000);
        let now = threads();
        let mut names = vec![];
        for (id, (name, ms)) in before {
            if name.starts_with("Script") && now.get(&id).is_some_and(|t| t.1 - ms > 500.) {
                names.push(name);
            }
        }
        names
    };
    for script in PAGES {
        b.host().open_tab(page(script), false);
        pump(b, 1800);
        let running = busy(b);
        let tab = b.host().tabs.active;
        b.host().action(Action::CloseTab(tab));
        pump(b, 1000);
        let left = busy(b);
        println!("ENDLESS {script}: open {running:?}, closed {left:?}");
        if running.is_empty() || !left.is_empty() {
            return Err(format!("{script} still runs"));
        }
    }
    // A page that hangs once, and is well after the user loads it again.
    let url = Url::parse("https://example.com/").unwrap();
    b.host().open_tab(url, false);
    until_true(b, "a page", "document.readyState==='complete'", 20)?;
    b.run("setTimeout(()=>{for(;;);},10)");
    pump(b, 4000);
    b.host().action(Action::Reload);
    until_true(b, "reloaded", "document.links.length===1", 15)?;
    if !busy(b).is_empty() {
        return Err("the old page still runs".into());
    }
    Ok("關閉後停止，重新載入後恢復".into())
}

/// Visit one page again and again. What stays after its tab is closed has leaked.
fn leak(b: &mut Browser, url: &str) -> Step {
    let first = b.host().tabs.active;
    let mut sizes = vec![];
    let quick: Option<usize> = std::env::var("WISP_SITE_COUNT")
        .ok()
        .and_then(|count| count.parse().ok());
    let pause = if quick.is_some() { 250 } else { 1500 };
    for _ in 0..quick.unwrap_or(7) {
        b.host().open_tab(Url::parse(url).unwrap(), false);
        let begin = Instant::now();
        b.wait("a visit", |h| {
            h.view.load_status() == libservo::LoadStatus::Complete
                || begin.elapsed() > Duration::from_secs(5)
        });
        pump(b, pause);
        let tab = b.host().tabs.active;
        if tab != first {
            b.host().action(Action::CloseTab(tab));
        }
        b.host().tabs.closed.clear();
        pump(b, pause);
        sizes.push(usage()[2].round());
    }
    paths(b);
    Ok(format!("{sizes:?} MB"))
}

fn soak(b: &mut Browser) -> Step {
    let minutes: f64 = std::env::var("WISP_SITE_MINUTES").unwrap().parse().unwrap();
    let list: Vec<&str> = include_str!("../../tests/daily11a.tsv")
        .lines()
        .filter(|line| {
            let only = std::env::var("WISP_SITE_ONLY").unwrap_or_default();
            let name = line.split('\t').next().unwrap();
            only.is_empty() || only.split(',').any(|site| site == name)
        })
        .filter_map(|line| line.split('\t').nth(1))
        .collect();
    let start = Instant::now();
    let (mut visits, mut slow, mut worst, mut round) = (0, 0, 0., 0);
    let first = b.host().tabs.active;
    println!("round minutes private_ws commit threads");
    while start.elapsed().as_secs_f64() < minutes * 60. {
        for url in &list {
            b.host().open_tab(Url::parse(url).unwrap(), false);
            let begin = Instant::now();
            b.wait("a visit", |h| {
                h.view.load_status() == libservo::LoadStatus::Complete
                    || begin.elapsed() > Duration::from_secs(8)
            });
            b.run("scrollBy(0,900)");
            pump(b, 1200);
            // How long the page keeps the user waiting.
            let asked = Instant::now();
            let _ = ask(b, "1");
            let wait = asked.elapsed().as_secs_f64();
            worst = f64::max(worst, wait);
            slow += usize::from(wait > 1.);
            visits += 1;
            if std::env::var_os("WISP_SITE_DETAIL").is_some() {
                let mut before = threads();
                pump(b, 500);
                before.retain(|_, (name, _)| name.starts_with("Script"));
                let now = threads();
                let busy: Vec<_> = before
                    .iter()
                    .filter_map(|(id, (name, ms))| Some((name, now.get(id)?.1 - ms)))
                    .filter(|(_, ms)| *ms > 350.)
                    .collect();
                let newest = before
                    .keys()
                    .filter_map(|id| now.get(id)?.0.split_once('#')?.1.parse::<u32>().ok());
                let newest = newest.max();
                println!(
                    "VISIT {:6.0} {wait:.1}s newest {newest:?} busy {busy:?} {url}",
                    usage()[2]
                );
            }
            // Return to an older tab, then close the oldest.
            let ids: Vec<u64> = b.host().tabs.items.iter().map(|tab| tab.id).collect();
            if ids.len() > 5 {
                b.host().action(Action::Select(ids[2]));
                pump(b, 700);
                b.host().action(Action::CloseTab(ids[1]));
            }
        }
        let ids: Vec<u64> = b.host().tabs.items.iter().map(|tab| tab.id).collect();
        for id in ids.into_iter().filter(|id| *id != first) {
            b.host().action(Action::CloseTab(id));
        }
        b.host().tabs.closed.clear();
        pump(b, 5000);
        round += 1;
        let [_, private, commit] = usage();
        println!(
            "{round} {:.1} {private:.0} {commit:.0} {}",
            start.elapsed().as_secs_f64() / 60.,
            threads().len()
        );
        if std::env::var_os("WISP_SITE_DETAIL").is_some() {
            println!("HEAP {round} {:.0?}", heaps());
            let before = threads();
            pump(b, 3000);
            println!("BUSY {}", super::footprint::busiest(&before, 3.));
            paths(b);
        }
        // Do not take the memory of the whole computer.
        if commit > 6000. {
            return Err(format!("{commit:.0} MB after {visits} visits"));
        }
    }
    Ok(format!(
        "{visits} 次造訪，{slow} 次超過 1 秒沒有回應，最久 {worst:.1} 秒"
    ))
}

#[test]
#[ignore = "Phase 16: daily use on public sites"]
fn phase16_site() {
    let id = std::env::var("WISP_SITE").unwrap();
    let given = std::env::var("WISP_SITE_LINE").ok();
    let line = given.as_deref().unwrap_or_else(|| {
        let mut lines = include_str!("../../tests/phase16.tsv").lines();
        lines
            .find(|line| line.split('\t').next() == Some(&id))
            .unwrap()
    });
    let mut parts = line.split('\t').skip(1);
    let (task, url) = (parts.next().unwrap(), parts.next().unwrap());
    let (one, two) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let stage = std::env::var("WISP_SITE_STAGE").unwrap_or_default();
    let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(if task == "shadow" {
            "shadow_styles.html"
        } else {
            "editing.html"
        });
    let page = Url::from_file_path(page).unwrap();
    let mut b = Browser::open(match url {
        _ if stage == "second" => "wisp:home",
        "file" => page.as_str(),
        _ => url,
    });
    b.wait("a window", |_| true);
    let _ = b
        .host()
        .window
        .request_inner_size(LogicalSize::new(1440, 900));
    let result = match task {
        "search" => search(&mut b, one, "Rust", two),
        "login" => log_in(&mut b),
        "editor" => editor(&mut b),
        "typing" => typing(&mut b),
        "shadow" => until_true(&mut b, "styles", "document.title==='SHADOW ok'", 15)
            .map(|()| "加入、移除、修改 shadow root 的樣式".to_owned()),
        "upload" => upload(&mut b),
        "download" => download(&mut b),
        "play" => play(&mut b, one),
        "sleep" => sleep(&mut b),
        "restart" => restart(&mut b, &stage),
        "look" => look(&mut b),
        "view" => view(&mut b, &id),
        "soak" => soak(&mut b),
        "endless" => endless(&mut b),
        "leak" => leak(&mut b, one),
        _ => unreachable!("{task}"),
    };
    capture_overlay(b.host(), &format!("phase16-{id}{stage}"));
    let (mark, text) = match &result {
        Ok(text) => ("ok", text),
        Err(text) => ("FAIL", text),
    };
    println!(
        "SITE\t{id}{stage}\t{mark}\t{}",
        text.replace(['\n', '\t'], " ")
    );
    b.host().action(Action::Close);
}
