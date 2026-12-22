//! Phase 11D desktop acceptance: downloads that a site starts, and uploads.
use super::login::{Browser, page, respond, serve};
use super::*;
use crate::browser::downloads::State;
use std::io::{Read, Write};
use std::path::Path;

const PAGE: &str = r#"<style>*{margin:0}#zone,#field,label{display:block;width:300px;height:60px}</style>
<div id=zone>zone</div><input type=file id=field multiple><label><input type=file id=one hidden>label</label><p id=other>text</p>
<a id=attach href=/attach>a</a><a id=redirect href=/redirect>a</a><a id=pdf href=/files/report>a</a>
<a id=named href=/plain.txt download="改名.txt">a</a><a id=plain href=/plain.txt download>a</a>
<a id=data href="data:text/plain;base64,5ris6Kmm" download="data.txt">a</a>
<script>
window.alive=1;window.log=[];addEventListener('keydown',e=>log.push('key'),true);const $=id=>document.getElementById(id);
async function list(files){return (await Promise.all([...files].map(async f=>f.name+':'+await f.text()))).join('|')}
for(const id of ['field','one'])$(id).onchange=async e=>log.push(id+'='+await list(e.target.files));
$('zone').ondragover=e=>{e.preventDefault();log.push('over:'+[...e.dataTransfer.types])};
$('zone').ondrop=async e=>{e.preventDefault();const files=e.dataTransfer.files;const text=await list(files);
 const data=new FormData();data.append('f',files[0]);const r=await fetch('/upload',{method:'POST',body:data});
 log.push('drop='+text+'='+await r.text())};
function blob(text,name){const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([text]));a.download=name;a.click();URL.revokeObjectURL(a.href)}
</script>"#;

fn slow() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 1000000\r\n\r\nstart");
            // Hold the connection open until the browser gives up on it.
            let _ = stream.read(&mut [0; 16]);
        }
    });
    port
}

fn saved(b: &mut Browser, dir: &Path, name: &str, body: &str) {
    let count = b.host().tabs.downloads.jobs.len();
    b.wait(name, |h| {
        h.tabs
            .downloads
            .jobs
            .iter()
            .any(|j| j.name == name && matches!(j.state(), State::Done(_) | State::Failed(_)))
    });
    let state = {
        let jobs = &b.host().tabs.downloads.jobs;
        jobs.iter().rfind(|j| j.name == name).unwrap().state()
    };
    let State::Done(path) = state else {
        panic!("{name}: {state:?} after {count} jobs");
    };
    assert_eq!(path.parent(), Some(dir));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), body, "{name}");
    b.host().action(Action::Dismiss);
    b.host().tabs.downloads.jobs.clear();
    // Forget the burst counter between unrelated cases.
    b.host().tabs.downloads = Default::default();
    std::fs::remove_file(path).unwrap();
    // The page that started the download is still there, with its state.
    assert_eq!(b.js("alive"), "1");
    assert_eq!(b.js("location.pathname+location.hash"), "/");
}

fn drop_on(b: &mut Browser, id: &str, paths: &[&Path]) {
    let at = b.js(&format!(
        "(()=>{{const r=$('{id}').getBoundingClientRect();return (r.x+20)*devicePixelRatio+','+(r.y+10)*devicePixelRatio}})()"
    ));
    let (x, y) = at.split_once(',').unwrap();
    let h = b.host();
    h.cursor = DevicePoint::new(
        x.parse::<f32>().unwrap() + h.viewport.x as f32,
        y.parse::<f32>().unwrap() + h.viewport.y as f32,
    );
    h.drop_at_cursor(paths.iter().map(|p| p.to_path_buf()).collect());
}

#[test]
#[ignore = "Phase 11D desktop acceptance: attachments, blobs, cancellation, pickers and drops"]
fn phase11d_files() {
    let dir = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    // SAFETY: This test runs alone in its process, before any other thread.
    unsafe { std::env::set_var("WISP_TEST_DOWNLOADS", dir.path()) };
    let port = serve(|line, request| {
        let signed = request.contains("sid=ok");
        match line {
            "GET /" => page("Files", PAGE).replacen(
                "Connection:",
                "Set-Cookie: sid=ok; HttpOnly; Path=/\r\nConnection:",
                1,
            ),
            "GET /attach" if signed && request.to_ascii_lowercase().contains("referer: http") => {
                respond(
                    "200 OK",
                    "Content-Disposition: attachment; filename=\"x.csv\"; filename*=UTF-8''%E5%AD%A3%E5%A0%B1.csv\r\nETag: \"1\"\r\n",
                    "a,b",
                )
            }
            "GET /redirect" => respond("302 Found", "Location: /attach\r\n", ""),
            "GET /files/report" => {
                respond("200 OK", "", "PK").replace("text/html; charset=utf-8", "application/zip")
            }
            "GET /plain.txt" => respond("200 OK", "Cache-Control: max-age=600\r\n", "plain")
                .replace("text/html", "text/plain"),
            "POST /upload" => respond(
                "200 OK",
                "",
                &format!("{}", request.contains("第一.txt") || request.contains("%")),
            ),
            // Servo sends cookies but no referrer for window.open().
            "GET /window" if signed => respond(
                "200 OK",
                "Content-Disposition: attachment; filename=window.csv\r\n",
                "a,b",
            ),
            _ => respond("403 Forbidden", "", "denied"),
        }
    });
    let slow = slow();
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Files");
    let root = dir.path();

    b.run("$('attach').click()");
    saved(&mut b, root, "季報.csv", "a,b");
    println!("attachment ok");
    b.run("$('redirect').click()");
    saved(&mut b, root, "季報.csv", "a,b");
    b.run("$('pdf').click()");
    saved(&mut b, root, "report.zip", "PK");
    b.run("$('named').click()");
    saved(&mut b, root, "改名.txt", "plain");
    // The second request can be answered by the HTTP cache.
    b.run("$('plain').click()");
    saved(&mut b, root, "plain.txt", "plain");
    b.run("$('data').click()");
    saved(&mut b, root, "data.txt", "測試");
    b.run("blob('內容','匯出.txt')");
    saved(&mut b, root, "匯出.txt", "內容");
    println!("page downloads ok");
    b.run("{const f=document.createElement('iframe');f.src='/attach';document.body.append(f)}");
    saved(&mut b, root, "季報.csv", "a,b");
    b.run("open('/window')");
    saved(&mut b, root, "window.csv", "a,b");
    b.wait("download window closed", |h| h.tabs.items.len() == 1);
    println!("frames and windows ok");

    // The user's own command saves types that would be displayed.
    let base = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    b.host()
        .action(Action::Download(base.join("plain.txt").unwrap()));
    saved(&mut b, root, "plain.txt", "plain");
    b.host()
        .action(Action::Download(base.join("missing").unwrap()));
    b.wait("failure", |h| {
        h.tabs
            .downloads
            .jobs
            .iter()
            .any(|j| matches!(j.state(), State::Failed(reason) if reason.contains("403")))
    });
    b.host().action(Action::Dismiss);
    assert_eq!(b.js("alive"), "1");

    // A page cannot fill the disk without the user noticing.
    b.host().tabs.downloads = Default::default();
    b.run("for(let i=0;i<5;i++)setTimeout(()=>blob('n','many.txt'),i*150)");
    b.wait("burst", |h| h.tabs.downloads.jobs.len() == 5);
    let asking = |h: &ServoHost| {
        let jobs = &h.tabs.downloads.jobs;
        jobs.iter()
            .filter(|j| matches!(j.state(), State::Asking))
            .count()
    };
    assert_eq!(asking(b.host()), 2);
    capture_overlay(b.host(), "phase11d-downloads");
    b.host().action(Action::AllowDownloads);
    b.wait("allowed", |h| h.tabs.downloads.active_count() == 0);
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 5);

    // Cancelling removes the partial file and closes the connection.
    b.host().tabs.downloads = Default::default();
    b.host().action(Action::Dismiss);
    b.host().action(Action::Download(
        Url::parse(&format!("http://127.0.0.1:{slow}/big.zip")).unwrap(),
    ));
    let partial = || {
        std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .any(|f| f.file_name().to_string_lossy().ends_with(".part"))
    };
    b.wait("partial file", |_| partial());
    b.host().tabs.downloads.jobs[0].cancel();
    b.wait("cancelled", |_| !partial());
    b.host().action(Action::Dismiss);
    println!("limits and cancellation ok");

    let (first, second) = (source.path().join("第一.txt"), source.path().join("b.txt"));
    std::fs::write(&first, "一").unwrap();
    std::fs::write(&second, "2").unwrap();
    drop_on(&mut b, "field", &[&first, &second]);
    b.expect("log.join()", "field=第一.txt:一|b.txt:2");
    b.run("log.length=0");
    drop_on(&mut b, "zone", &[&first, &second]);
    b.expect("log.join()", "over:Files,drop=第一.txt:一|b.txt:2=true");
    b.run("log.length=0");
    // Dropping elsewhere neither uploads nor opens the file.
    drop_on(&mut b, "other", &[&first]);
    let start = Instant::now();
    b.wait("ignored drop", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    assert_eq!(b.js("log.length+location.pathname"), "0/");
    println!("drops ok");

    // The real system dialog opens over the window, and closing it cancels.
    b.click("field");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let class: Vec<u16> = "#32770\0".encode_utf16().collect();
        let mut dialog = std::ptr::null_mut();
        b.wait("file dialog", |_| {
            let mut owner = 0;
            // SAFETY: The class name is terminated and outlives the call.
            unsafe {
                dialog = FindWindowW(class.as_ptr(), std::ptr::null());
                GetWindowThreadProcessId(dialog, &mut owner);
                owner == std::process::id() && IsWindowVisible(dialog) != 0
            }
        });
        // SAFETY: Posting to a window handle is valid even after it closes.
        unsafe { PostMessageW(dialog, WM_CLOSE, 0, 0) };
    }
    // The files chosen before stay selected.
    b.wait("dialog closed", |h| !h.delegate.files.busy());
    assert_eq!(b.js("log.length+''+$('field').files.length"), "02");
}
