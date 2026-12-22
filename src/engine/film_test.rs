//! Phase 13 desktop acceptance: pages in full screen.
use super::login::{Browser, page, respond, serve};
use super::*;

const PAGE: &str = r#"<style>body{margin:0;background:#246}#box{width:300px;height:120px;background:#c63}
iframe{width:300px;height:120px;border:0;display:block}</style>
<div id=box>box</div><iframe id=near src="/frame"></iframe><iframe id=far></iframe><a href="/next">next</a>
<script>const $=id=>document.getElementById(id);window.log=[];
document.onfullscreenchange=()=>log.push(document.fullscreenElement?document.fullscreenElement.id:'none');
$('box').onclick=()=>document.fullscreenElement?document.exitFullscreen():$('box').requestFullscreen();
$('far').allow='fullscreen';$('near').allowFullscreen=$('far').allowFullscreen=true;
$('far').src=location.href.replace('127.0.0.1','localhost').replace(/\/$/,'/frame');
</script>"#;
const FRAME: &str = r#"<style>body{margin:0;background:#174}</style><div id=in style="height:100vh;background:#385">in</div>
<script>window.onclick=()=>document.fullscreenElement?document.exitFullscreen():document.getElementById('in').requestFullscreen()</script>"#;

pub(super) fn settle(b: &mut Browser, ms: u64) {
    let start = Instant::now();
    b.wait("settle", |_| start.elapsed() > Duration::from_millis(ms));
}

fn full(h: &ServoHost) -> bool {
    let screen = h.window.current_monitor().unwrap().size();
    h.film.is_some()
        && h.window.fullscreen().is_some()
        && h.context.size() == screen
        && (h.viewport.x, h.viewport.y) == (0, 0)
}

fn normal(b: &mut Browser, size: PhysicalSize<u32>) {
    b.wait("normal window", |h| {
        h.film.is_none() && h.window.fullscreen().is_none() && h.context.size() == size
    });
    assert!(b.host().viewport.y > 0);
}

#[test]
#[ignore = "Phase 13 desktop acceptance: page fullscreen"]
fn phase13_fullscreen() {
    // The second address is another site for Servo.
    let port = serve(|line, _| match line {
        "GET /" => page("Film", PAGE),
        "GET /frame" => page("Frame", FRAME),
        "GET /next" => page("Next", "next"),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Film");
    settle(&mut b, 500);
    let size = b.host().context.size();
    let before = b.host().viewport;

    // Without a click the page has no right to the whole screen.
    b.run("$('box').requestFullscreen().catch(()=>log.push('refused'))");
    b.expect("log.join()", "refused");
    assert!(b.host().film.is_none());
    b.run("log.length=0");

    b.click("box");
    b.wait("page fullscreen", full);
    let screen = b.host().context.size();
    b.expect("log.join()", "box");
    b.expect("$('box').offsetWidth===innerWidth", "true");
    assert_eq!(b.host().viewport.size, screen);
    b.wait("frame", |h| {
        h.window.request_redraw();
        !h.delegate.main_dirty.get()
    });
    capture_overlay(b.host(), "phase13-fullscreen");
    // No resize border and no hidden toolbar at the edges.
    b.host().cursor_moved(PhysicalPosition::new(200., 1.));
    assert!(b.host().over_page() && b.host().edge().is_none());
    // Escape and F11 both run this.
    b.host().action(Action::Fullscreen);
    normal(&mut b, size);
    assert_eq!(b.host().viewport.size, before.size);
    b.expect("log.join()", "box,none");
    println!("enter and escape ok");

    b.click("box");
    b.wait("again", full);
    // The window can be ready before the page knows.
    b.expect("document.fullscreenElement?.id", "box");
    b.click("box");
    normal(&mut b, size);
    b.expect("document.fullscreenElement", "null");
    println!("page exit ok");

    b.click("near");
    b.wait("same-site frame", full);
    b.expect("document.fullscreenElement.id", "near");
    b.host().action(Action::Fullscreen);
    normal(&mut b, size);
    b.expect("document.fullscreenElement", "null");
    println!("same-site frame ok");

    b.click("far");
    settle(&mut b, 700);
    assert!(b.host().film.is_none() && b.host().window.fullscreen().is_none());
    b.click("far");
    println!("other-site frame stays in its place");

    // Full screen chosen by the user survives the page's own.
    b.host().action(Action::Fullscreen);
    b.wait("window fullscreen", |h| h.context.size() == screen);
    b.click("box");
    b.wait("page over window", full);
    b.click("box");
    b.wait("window remains", |h| h.film.is_none());
    settle(&mut b, 200);
    assert!(b.host().window.fullscreen().is_some() && b.host().viewport.y > 0);
    b.host().action(Action::Fullscreen);
    normal(&mut b, size);
    println!("user fullscreen ok");

    // Leaving the document or the tab returns the window.
    b.click("box");
    b.wait("before navigation", full);
    b.run("location.href='/next'");
    b.title("Next");
    normal(&mut b, size);
    b.run("history.back()");
    b.title("Film");
    settle(&mut b, 300);
    b.click("box");
    b.wait("before new tab", full);
    let first = b.host().tabs.active;
    b.host().action(Action::New);
    normal(&mut b, size);
    b.host().action(Action::Select(first));
    b.expect("document.fullscreenElement", "null");
    println!("navigation and tabs ok");

    // Either half of a split view may fill the window.
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    b.host().action(Action::Pane(url, false));
    b.wait("pane", |h| {
        let side = h.secondary.as_ref().unwrap();
        side.view.load_status() == libservo::LoadStatus::Complete
    });
    settle(&mut b, 300);
    let (left, right) = {
        let h = b.host();
        (h.viewport, h.secondary.as_ref().unwrap().layout.right)
    };
    // The real mouse may rest over the other half, which would then get the click.
    b.host().cursor_moved(PhysicalPosition::new(
        f64::from(left.x) + 40.,
        f64::from(left.y) + 40.,
    ));
    b.click("box");
    b.wait("left half", full);
    assert_eq!(b.host().viewport.size, screen);
    assert!(!b.host().right_hit());
    b.host().action(Action::Fullscreen);
    normal(&mut b, size);
    assert_eq!(b.host().viewport.size, left.size);
    let at = PhysicalPosition::new(f64::from(right.x) + 40., f64::from(right.y) + 40.);
    b.host().cursor_moved(at);
    for state in [ElementState::Pressed, ElementState::Released] {
        b.host().mouse(MouseButton::Left, state);
    }
    b.wait("right half", |h| {
        h.film.is_some()
            && h.context.size() == screen
            && h.secondary.as_ref().unwrap().layout.right.size == screen
    });
    // The real mouse may have left the window in the meantime.
    b.host().cursor_moved(at);
    assert!(b.host().right_hit());
    b.wait("right frame", |h| {
        h.window.request_redraw();
        !h.delegate.side_dirty.get()
    });
    capture_overlay(b.host(), "phase13-split");
    b.host().action(Action::Fullscreen);
    normal(&mut b, size);
    let h = b.host();
    let now = h.secondary.as_ref().unwrap().layout.right;
    assert_eq!((now.x, now.y, now.size), (right.x, right.y, right.size));
    println!("split view ok");

    let hidden = "document.body.style.cursor='none';$('box').style.cursor='none'";
    b.host().action(Action::EndPane);
    b.run(hidden);
    let area = b.host().viewport;
    let at = PhysicalPosition::new(f64::from(area.x) + 40., f64::from(area.y) + 40.);
    b.host().cursor_moved(at);
    // The real mouse may leave the window at any time.
    let start = Instant::now();
    while !b.host().cursor_hidden {
        assert!(start.elapsed() < Duration::from_secs(8), "hidden cursor");
        b.host().cursor_moved(at);
        b.host().window.request_redraw();
        settle(&mut b, 50);
    }
    // The browser's own controls always show it.
    let bar = PhysicalPosition::new(300., 5.);
    // The real mouse may leave the window at any time.
    let start = Instant::now();
    while b.host().cursor_hidden {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "cursor over toolbar"
        );
        b.host().cursor_moved(bar);
        b.host().window.request_redraw();
        settle(&mut b, 50);
    }
    println!("cursor ok");
}

const PLAYER: &str = r#"<style>body{margin:0;background:#222}video{display:block;width:640px;height:360px}</style>
<video id=v controls></video><script>const $=id=>document.getElementById(id),v=$('v');
window.log=[];window.changes=[];window.worst=0;
const c=document.createElement('canvas');c.width=c.height=1;const g=c.getContext('2d',{willReadFrequently:true});
const names={'255,255,255':'white','255,0,0':'red','0,255,0':'green','0,0,255':'blue'};
window.color=()=>{g.drawImage(v,0,0,1,1);const p=[...g.getImageData(0,0,1,1).data].slice(0,3);
return names[p.map(x=>x>150?255:x<100?0:x)]||p.join()};
for(const e of ['seeked','ended','error','stalled'])v.addEventListener(e,()=>log.push(e));
let last='',then=performance.now();
(function watch(){const now=performance.now();if(!v.paused){worst=Math.max(worst,now-then);const n=color();
if(n!==last){changes.push([n,v.currentTime]);last=n}}then=now;requestAnimationFrame(watch)})();
v.src='/clip';</script>"#;

/// Four colours of three seconds each, with a quiet tone.
fn clip(kind: &str) -> Vec<u8> {
    let path = format!("target/phase13-clip.{kind}");
    if !std::path::Path::new(&path).exists() {
        let (video, audio, mux) = if kind == "mp4" {
            (
                "x264enc speed-preset=veryfast key-int-max=60 ! h264parse",
                "avenc_aac",
                "mp4mux faststart=true",
            )
        } else {
            ("vp9enc deadline=1 cpu-used=8", "opusenc", "webmmux")
        };
        // One raw file keeps the time line free of gaps.
        let raw = format!("{path}.raw");
        let (w, h) = (320, 180);
        let mut data = Vec::with_capacity(360 * w * h * 3 / 2);
        // White, red, green and blue in BT.601.
        for [y, u, v] in [
            [235, 128, 128],
            [81, 90, 240],
            [145, 54, 34],
            [41, 240, 110],
        ] {
            for _ in 0..90 {
                for (value, size) in [(y, w * h), (u, w * h / 4), (v, w * h / 4)] {
                    data.resize(data.len() + size, value);
                }
            }
        }
        std::fs::write(&raw, data).unwrap();
        let line = format!(
            "-q -e {mux} name=m ! filesink location={path} \
             filesrc location={raw} ! \
             rawvideoparse format=i420 width={w} height={h} framerate=30/1 colorimetry=bt601 ! \
             videoscale ! video/x-raw,width=1280,height=720 ! {video} ! queue ! m. \
             audiotestsrc volume=0.01 samplesperbuffer=1600 num-buffers=360 ! \
             audio/x-raw,rate=48000,channels=2 ! audioconvert ! {audio} ! queue ! m."
        );
        let done = std::process::Command::new("gst-launch-1.0.exe")
            .args(line.split_whitespace())
            .status()
            .unwrap();
        let _ = std::fs::remove_file(raw);
        assert!(done.success());
    }
    std::fs::read(path).unwrap()
}

fn stream(kind: &'static str) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let data = std::sync::Arc::new(clip(kind));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let data = data.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
                let first = lines
                    .next()
                    .unwrap_or(Ok(String::new()))
                    .unwrap_or_default();
                let range = lines
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .filter_map(|line| {
                        let line = line.to_ascii_lowercase();
                        let (start, end) = line.strip_prefix("range: bytes=")?.split_once('-')?;
                        Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()))
                    })
                    .last();
                if !first.starts_with("GET /clip") {
                    let answer = if first.starts_with("GET / ") {
                        page("Player", PLAYER)
                    } else {
                        respond("404 Not Found", "", "")
                    };
                    let _ = socket.write_all(answer.as_bytes());
                    return;
                }
                let end = range.and_then(|r| r.1).unwrap_or(data.len() - 1);
                let (start, end) = (range.map_or(0, |r| r.0), end.min(data.len() - 1));
                let status = if range.is_some() {
                    format!(
                        "206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}",
                        data.len()
                    )
                } else {
                    "200 OK".into()
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: video/{kind}\r\nAccept-Ranges: bytes\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    end + 1 - start
                );
                let _ = socket.write_all(head.as_bytes());
                let _ = socket.write_all(&data[start..=end]);
            });
        }
    });
    port
}

fn playback(kind: &'static str) {
    let port = stream(kind);
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Player");
    b.expect("v.readyState>=3", "true");
    b.expect("Math.round(v.duration)", "12");
    b.run("v.play()");
    b.expect("v.currentTime>4", "true");
    let changes = b.js("JSON.stringify(changes)");
    let worst = b.js("Math.round(worst)");
    println!("{kind} changes {changes}, longest frame gap {worst} ms");
    // The picture follows the clock that the sound runs on.
    let changes: Vec<(String, f64)> = serde_json::from_str(&changes).unwrap();
    let (_, at) = changes.iter().find(|c| c.0 == "red").expect("red scene");
    assert!((at - 3.).abs() < 0.12, "picture is {} s off", at - 3.);

    let seek = |b: &mut Browser, to: f64, color: &str| {
        b.run("log.length=0");
        let start = Instant::now();
        b.run(&format!("v.currentTime={to}"));
        b.expect("log.includes('seeked')", "true");
        let done = start.elapsed();
        b.expect("color()", color);
        println!(
            "{kind} seek to {to}: {done:?}, picture {:?}",
            start.elapsed()
        );
    };
    seek(&mut b, 9.5, "blue");
    b.expect("!v.paused&&v.currentTime>9.6", "true");
    b.run("v.pause()");
    seek(&mut b, 1., "white");
    seek(&mut b, 7., "green");
    assert_eq!(b.js("v.paused&&Math.abs(v.currentTime-7)<0.1"), "true");
    // Dragging the slider sends many positions. The last one counts.
    b.run("log.length=0;let i=0;const t=setInterval(()=>{v.currentTime=[1,8,2,10,4,11,0.5,7.5,10.5,4.2][i++];if(i===10){clearInterval(t);log.push('sent')}},40)");
    b.expect("log.includes('sent')&&!v.seeking", "true");
    b.expect("color()+Math.round(v.currentTime)", "red4");
    println!("{kind} scrubbing ok");

    b.run("v.play();v.onclick=()=>v.requestFullscreen()");
    b.run("v.controls=false");
    let before = b.js("v.currentTime").parse::<f64>().unwrap();
    b.click("v");
    b.wait("video fullscreen", full);
    b.expect(&format!("v.currentTime>{}", before + 1.), "true");
    assert_eq!(b.js("v.offsetWidth===innerWidth&&!v.paused"), "true");
    b.wait("display on", |h| h.display_kept);
    capture_overlay(b.host(), &format!("phase13-{kind}"));
    b.host().action(Action::Fullscreen);
    b.wait("window back", |h| h.film.is_none());
    b.expect("!v.paused", "true");
    println!("{kind} fullscreen playback ok");

    b.run("v.playbackRate=2;v.currentTime=6");
    b.expect("!v.seeking&&v.currentTime>6.1", "true");
    let start = (
        Instant::now(),
        b.js("v.currentTime").parse::<f64>().unwrap(),
    );
    settle(&mut b, 1500);
    let now = b.js("v.currentTime").parse::<f64>().unwrap();
    let rate = (now - start.1) / start.0.elapsed().as_secs_f64();
    println!("{kind} speed {rate:.2}");
    assert!((1.7..2.3).contains(&rate));
    b.run("log.length=0;v.playbackRate=1;v.currentTime=11.3");
    b.expect("log.includes('ended')&&v.ended", "true");
    b.wait("display released", |h| !h.display_kept);
    b.run("v.play()");
    b.expect("!v.ended&&v.currentTime>0.3&&v.currentTime<3", "true");
    assert_eq!(b.js("v.error"), "null");
    println!("{kind} end and replay ok");
}

#[test]
#[ignore = "Phase 13 desktop acceptance: H.264 playback, seeking and sync"]
fn phase13_media_mp4() {
    playback("mp4");
}

#[test]
#[ignore = "Phase 13 desktop acceptance: VP9 playback, seeking and sync"]
fn phase13_media_webm() {
    playback("webm");
}

#[test]
#[ignore = "Phase 13 desktop acceptance: streaming playlists fail cleanly"]
fn phase13_playlist() {
    let port = serve(|line, _| match line {
        "GET /" => page(
            "Playlist",
            "<script>window.log=[];const v=document.createElement('video');v.onerror=()=>log.push(v.error.code);v.src='/list.m3u8';document.documentElement.append(v)</script>",
        ),
        "GET /list.m3u8" => respond(
            "200 OK",
            "",
            "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\ns.ts\n",
        )
        .replace("text/html; charset=utf-8", "application/vnd.apple.mpegURL"),
        _ => respond("404 Not Found", "", ""),
    });
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/"));
    b.title("Playlist");
    b.expect("log.join()", "4");
    b.expect("document.readyState", "complete");
    assert_eq!(b.js("v.canPlayType('application/vnd.apple.mpegurl')"), "");
    assert_eq!(
        b.js("v.canPlayType('video/mp4; codecs=\"avc1.42E01E, mp4a.40.2\"')"),
        "probably"
    );
    assert_eq!(b.js("typeof MediaSource"), "function");
}
