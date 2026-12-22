//! Pages append pieces of a film themselves, as every large video site does.
use super::film::settle;
use super::login::{Browser, page, respond};
use super::*;

/// Four colors of three seconds each: two qualities and a quiet tone.
fn files(kind: &str) -> [Vec<u8>; 3] {
    let path = |name: &str| format!("target/stream-{name}.{kind}");
    if !std::path::Path::new(&path("sound")).exists() {
        let raw = format!("target/stream-{kind}.raw");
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
        let (video, audio, mux) = if kind == "mp4" {
            (
                "x264enc speed-preset=veryfast key-int-max=30 ! h264parse",
                "avenc_aac",
                "mp4mux fragment-duration=1000",
            )
        } else {
            (
                "vp9enc deadline=1 cpu-used=8 keyframe-max-dist=30",
                "opusenc",
                "webmmux",
            )
        };
        let picture = |name: &str, size: &str| {
            format!(
                "-q -e filesrc location={raw} ! \
                 rawvideoparse format=i420 width={w} height={h} framerate=30/1 colorimetry=bt601 ! \
                 videoscale ! video/x-raw,{size} ! {video} ! {mux} ! filesink location={}",
                path(name)
            )
        };
        let lines = [
            picture("low", "width=320,height=180"),
            picture("high", "width=640,height=360"),
            format!(
                "-q -e audiotestsrc volume=0.01 samplesperbuffer=1600 num-buffers=360 ! \
                 audio/x-raw,rate=48000,channels=2 ! audioconvert ! {audio} ! {mux} ! \
                 filesink location={}",
                path("sound")
            ),
        ];
        for line in lines {
            let done = std::process::Command::new("gst-launch-1.0.exe")
                .args(line.split_whitespace())
                .status()
                .unwrap();
            assert!(done.success());
        }
        let _ = std::fs::remove_file(raw);
    }
    ["low", "high", "sound"].map(|name| std::fs::read(path(name)).unwrap())
}

fn serve(files: [Vec<u8>; 3]) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let files = std::sync::Arc::new(files);
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let files = files.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(socket.try_clone().unwrap())
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty());
                let first = lines.next().unwrap_or_default();
                lines.for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default();
                let file = match path {
                    "/low" => &files[0],
                    "/high" => &files[1],
                    "/sound" => &files[2],
                    _ => {
                        let answer = if path.starts_with("/?") {
                            page("Stream", include_str!("../../tests/stream.html"))
                        } else {
                            respond("404 Not Found", "", "")
                        };
                        let _ = socket.write_all(answer.as_bytes());
                        return;
                    }
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    file.len()
                );
                let _ = socket.write_all(head.as_bytes());
                let _ = socket.write_all(file);
            });
        }
    });
    port
}

fn open(kind: &'static str) -> Browser {
    let port = serve(files(kind));
    let mut b = Browser::open(&format!("http://127.0.0.1:{port}/?{kind}"));
    b.title("Stream");
    b.expect("log.join()", "open,ready");
    b
}

/// Fails with everything there is to know.
fn expect(b: &mut Browser, code: &str, value: &str) {
    let start = Instant::now();
    while b.js(code) != value {
        if start.elapsed() > Duration::from_secs(12) {
            let state = b.js("JSON.stringify([v.currentTime,v.readyState,v.seeking,v.paused,v.duration,source.readyState,ranges(v.buffered),ranges(picture.buffered),ranges(sound.buffered),color(),v.videoWidth,log.join()])");
            panic!("{code} is {:?}, not {value:?}: {state}", b.js(code));
        }
        settle(b, 30);
    }
}

fn number(b: &mut Browser, code: &str) -> f64 {
    b.js(code).parse().unwrap()
}

fn streaming(kind: &'static str) {
    let mut b = open(kind);
    assert_eq!(
        b.js("source.readyState+v.readyState+v.duration"),
        "open0NaN"
    );

    b.run("both('low',0,4)");
    expect(&mut b, "v.readyState", "4");
    expect(
        &mut b,
        "ranges(v.buffered)+'|'+Math.round(v.duration)",
        "0-4|12",
    );
    expect(&mut b, "color()", "white");
    assert_eq!(
        b.js("v.videoWidth+v.videoTracks.length+v.audioTracks.length"),
        "322"
    );
    b.run("v.play()");

    // The clock stops with the data and goes on with it.
    expect(&mut b, "log.includes('waiting')", "true");
    let stopped = number(&mut b, "v.currentTime");
    assert!((3.6..4.05).contains(&stopped), "stopped at {stopped}");
    settle(&mut b, 500);
    assert!((number(&mut b, "v.currentTime") - stopped).abs() < 0.1);
    assert_eq!(b.js("v.paused+','+v.readyState"), "false,2");
    b.run("log.length=0;both('low',4,8)");
    expect(&mut b, "log.includes('playing')&&v.currentTime>4.3", "true");
    assert_eq!(b.js("color()"), "red");
    println!("{kind}: waiting and going on ok");

    // Another quality replaces what has not been shown.
    b.run("log.length=0;feed(picture,'high',5,8)");
    expect(&mut b, "v.videoWidth", "640");
    expect(&mut b, "v.currentTime>6.2&&color()", "green");
    assert_eq!(b.js("log.includes('waiting')"), "false");
    assert_eq!(b.js("ranges(v.buffered)"), "0-8");
    println!("{kind}: another quality ok");

    // Several places without data, then one with data.
    b.run("log.length=0;v.currentTime=11;v.currentTime=9.2;v.currentTime=10.5");
    settle(&mut b, 300);
    assert_eq!(
        b.js("v.seeking+','+v.readyState+','+v.currentTime"),
        "true,1,10.5"
    );
    b.run("v.currentTime=1");
    expect(&mut b, "!v.seeking&&color()", "white");
    b.run("log.length=0;v.currentTime=10.5");
    settle(&mut b, 200);
    b.run("both('low',10,11)");
    expect(&mut b, "log.includes('seeked')&&color()", "blue");
    expect(
        &mut b,
        "log.includes('waiting')&&ranges(v.buffered)",
        "0-8,10-11",
    );
    println!("{kind}: seeking ok");

    b.run("both('low',11,1e9).then(()=>{source.endOfStream();log.length=0})");
    expect(&mut b, "log.includes('ended')&&v.ended", "true");
    assert_eq!(
        b.js("source.readyState+Math.round(v.currentTime)"),
        "ended12"
    );

    // Appending opens the source again.
    b.run("v.pause();v.currentTime=2;both('low',8,10)");
    expect(&mut b, "source.readyState+ranges(v.buffered)", "open0-12");
    b.run("picture.remove(3,5);sound.remove(3,5)");
    expect(
        &mut b,
        "!picture.updating&&!sound.updating&&ranges(v.buffered)",
        "0-3,5-12",
    );
    expect(&mut b, "!v.seeking&&color()", "white");
    assert_eq!(b.js("v.paused"), "true");
    b.run("source.duration=20");
    expect(&mut b, "v.duration+','+v.seekable.end(0)", "20,20");
    b.run("v.playbackRate=2;v.currentTime=7;log.length=0;v.play()");
    expect(
        &mut b,
        "log.includes('waiting')&&Math.round(v.currentTime)",
        "12",
    );
    println!("{kind}: end and removal ok");

    assert_eq!(b.js("v.error"), "null");
    // Broken data ends playback with an error, and the element can be used again.
    b.run("log.length=0;picture.appendBuffer(new Uint8Array(64))");
    expect(
        &mut b,
        "log.includes('error')&&v.error.code+source.readyState",
        "3ended",
    );
    b.run("v.removeAttribute('src');v.load()");
    expect(
        &mut b,
        "source.readyState+source.sourceBuffers.length",
        "closed0",
    );
    b.run("log.length=0;source.onsourceopen=()=>{picture=source.addSourceBuffer(types[0]);sound=source.addSourceBuffer(types[1]);if(kind==='mp4')picture.timestampOffset=-2/30;both('high',6,9)};v.srcObject=source;v.currentTime=7");
    expect(&mut b, "!v.seeking&&v.readyState>2&&color()", "green");
    assert_eq!(b.js("v.error+','+Math.round(v.currentTime)"), "null,7");
    println!("{kind}: error and second use ok");
}

#[test]
#[ignore = "Streaming desktop acceptance: H.264 and AAC in pieces"]
fn streaming_mp4() {
    streaming("mp4");
}

#[test]
#[ignore = "Streaming desktop acceptance: VP9 and Opus in pieces"]
fn streaming_webm() {
    streaming("webm");
}

#[test]
#[ignore = "Streaming desktop acceptance: what pages ask before they stream"]
fn streaming_support() {
    let mut b = open("mp4");
    for (kind, answer) in [
        ("video/mp4; codecs=\"avc1.640028\"", "true"),
        ("video/mp4; codecs=\"avc1.4d401f, mp4a.40.2\"", "true"),
        ("audio/mp4; codecs=\"mp4a.40.2\"", "true"),
        ("video/webm; codecs=\"vp9\"", "true"),
        (
            "video/webm; codecs=\"vp09.00.51.08.01.01.01.01.00\"",
            "true",
        ),
        ("audio/webm; codecs=\"opus\"", "true"),
        ("video/mp4; codecs=\"av01.0.08M.08\"", "true"),
        ("video/mp4; codecs=\"nonsense\"", "false"),
        ("video/mp4; codecs=\"avc1.640028\"; width=99999", "false"),
        ("video/mp2t; codecs=\"avc1.640028\"", "false"),
        ("", "false"),
    ] {
        assert_eq!(
            b.js(&format!("MediaSource.isTypeSupported('{kind}')")),
            answer,
            "{kind}"
        );
    }
    for (config, answer) in [
        (
            "{type:'media-source',video:{contentType:'video/mp4; codecs=\"avc1.640028\"',width:1920,height:1080,bitrate:5e6,framerate:30}}",
            "true,true",
        ),
        (
            "{type:'media-source',audio:{contentType:'audio/webm; codecs=opus'}}",
            "true,true",
        ),
        (
            "{type:'file',audio:{contentType:'audio/mpeg'}}",
            "true,true",
        ),
        (
            "{type:'media-source',video:{contentType:'video/webm; codecs=\"vp9\"',width:7680,height:4320,bitrate:5e7,framerate:60}}",
            "true,false",
        ),
        (
            "{type:'media-source',video:{contentType:'video/mp4; codecs=\"nonsense\"',width:640,height:360,bitrate:1e6,framerate:30}}",
            "false,false",
        ),
        ("{type:'media-source'}", "TypeError"),
        (
            "{type:'file',video:{contentType:'audio/mpeg',width:640,height:360,bitrate:1e6,framerate:30}}",
            "TypeError",
        ),
    ] {
        b.run(&format!("answer='';navigator.mediaCapabilities.decodingInfo({config}).then(i=>answer=i.supported+','+i.smooth,e=>answer=e.name)"));
        expect(&mut b, "answer", answer);
    }
    assert_eq!(b.js("(q=>q.totalVideoFrames+q.droppedVideoFrames+(q.creationTime>0))(v.getVideoPlaybackQuality())"), "1");
    let error =
        |code: &str| format!("(()=>{{try{{{code};return 'nothing'}}catch(e){{return e.name}}}})()");
    for (code, name) in [
        ("source.addSourceBuffer('')", "TypeError"),
        ("source.addSourceBuffer('text/plain')", "NotSupportedError"),
        (
            "new MediaSource().addSourceBuffer(types[0])",
            "InvalidStateError",
        ),
        ("new MediaSource().endOfStream()", "InvalidStateError"),
        ("source.duration=-1", "TypeError"),
        ("picture.remove(0,1)", "TypeError"),
        ("picture.appendWindowEnd=0", "TypeError"),
        (
            "picture.appendBuffer(new ArrayBuffer(1));picture.appendBuffer(new ArrayBuffer(1))",
            "InvalidStateError",
        ),
    ] {
        assert_eq!(b.js(&error(code)), name, "{code}");
    }
}

/// Changing the quality on many sites: a new source at the present position,
/// with everything arriving in another order each time.
fn streaming_again(kind: &'static str) {
    let mut b = open(kind);
    b.run(
        "window.round=0;window.bad=[];(async()=>{
const nap=ms=>new Promise(yes=>setTimeout(yes,ms));
const pick=n=>Math.floor(Math.random()*n);
for(;round<30;round++){
const s=new MediaSource,at=1+pick(80)/10,from=Math.floor(at)-(at>1?pick(2):0),order=pick(3),pause=pick(4)*20;
v.src=URL.createObjectURL(s);
if(order===0){v.currentTime=at;v.play().catch(()=>0)}
await new Promise(yes=>s.addEventListener('sourceopen',yes,{once:true}));
picture=s.addSourceBuffer(types[0]);sound=s.addSourceBuffer(types[1]);if(kind==='mp4')picture.timestampOffset=-2/30;
const name=pick(2)?'high':'low';s.duration=12;
if(order===1){v.currentTime=at;v.play().catch(()=>0)}
const fed=(async()=>{await feed(picture,name,from,from+2);await nap(pause);await feed(sound,'sound',from,from+3);await feed(picture,name,from+2,from+3)})();
if(order===2){await nap(pause);v.currentTime=at;v.play().catch(()=>0)}
const begun=performance.now();
while((v.seeking||v.currentTime<at+.2||v.readyState<3)&&performance.now()-begun<4000)await nap(20);
if(performance.now()-begun>=4000)bad.push([round,at,from,order,pause,v.seeking,v.currentTime,v.readyState,v.paused,ranges(v.buffered)].join(' '));
await fed}})();0",
    );
    let start = Instant::now();
    while number(&mut b, "round") < 30. {
        assert!(
            start.elapsed() < Duration::from_secs(80),
            "{}",
            b.js("round+bad.join('|')")
        );
        settle(&mut b, 200);
    }
    assert_eq!(
        b.js("bad.join('|')"),
        "",
        "round, start, from, order, pause, seeking, time, state, paused, data"
    );
    println!("{kind}: 30 sources in {:?}", start.elapsed());
}

#[test]
#[ignore = "Streaming desktop acceptance: one MP4 source after the other"]
fn streaming_again_mp4() {
    streaming_again("mp4");
}

#[test]
#[ignore = "Streaming desktop acceptance: one WebM source after the other"]
fn streaming_again_webm() {
    streaming_again("webm");
}

/// A real page: every line of `WISP_STREAM_STEPS` is "seconds script" or
/// "seconds @size width height", "seconds @hide" or "seconds @show" and is followed by that many seconds of samples and a picture.
#[test]
#[ignore = "Streaming desktop measurement: a public page and what its player does"]
fn streaming_site() {
    let url = std::env::var("WISP_STREAM_SITE").unwrap();
    let name = std::env::var("WISP_STREAM_NAME").unwrap_or_else(|_| "site".into());
    let steps = std::env::var("WISP_STREAM_STEPS").unwrap_or_else(|_| "15 0".into());
    let sample = "(()=>{const at=n=>Math.round(n*100)/100;\
        const all=r=>[...r.querySelectorAll('*')].flatMap(e=>e.localName==='video'||e.localName==='audio'?[e]:e.shadowRoot?all(e.shadowRoot):[]);\
        return Math.round(performance.now())+' '+JSON.stringify(all(document).filter(v=>v.currentSrc||v.srcObject||v.error).map(v=>({\
        src:v.currentSrc.slice(0,40),at:at(v.currentTime),of:at(v.duration),state:v.readyState,\
        frames:v.getVideoPlaybackQuality?.().totalVideoFrames,paused:v.paused,seeking:v.seeking,ended:v.ended,size:v.videoWidth+'x'+v.videoHeight,\
        error:v.error&&v.error.code+v.error.message,\
        has:[...Array(v.buffered.length).keys()].map(i=>at(v.buffered.start(i))+'-'+at(v.buffered.end(i))).join()})))})()";
    let mut b = Browser::open(&url);
    b.wait("a page", |h| {
        h.view.load_status() != libservo::LoadStatus::Started
    });
    for (index, line) in steps.lines().enumerate() {
        let (seconds, script) = line.split_once(' ').unwrap();
        println!("== {script}");
        if let Some((width, height)) = script
            .strip_prefix("@size ")
            .and_then(|s| s.split_once(' '))
        {
            let size = LogicalSize::<f64>::new(width.parse().unwrap(), height.parse().unwrap());
            let _ = b.host().window.request_inner_size(size);
        } else if script == "@hide" || script == "@show" {
            b.host().window.set_minimized(script == "@hide");
        } else {
            b.run(script);
        }
        for _ in 0..seconds.parse::<u32>().unwrap() {
            let host = b.host();
            host.paint_times.clear();
            host.draw_stats.take();
            host.pump_stats.take();
            settle(&mut b, 1000);
            println!("{}", b.js(sample));
            println!("   MiB {:?}", process_counters().map(|n| n / 1048576));
            let host = b.host();
            let mut gaps: Vec<_> = host
                .paint_times
                .windows(2)
                .map(|t| (t[1] - t[0]).as_secs_f32() * 1000.)
                .collect();
            gaps.sort_by(f32::total_cmp);
            let (draw, pump) = (host.draw_stats.get(), host.pump_stats.get());
            println!(
                "   paints {} gap ms median {:.1} late {:.1?} | draw {} max {} us | pump {} max {} us",
                gaps.len() + 1,
                gaps.get(gaps.len() / 2).unwrap_or(&0.),
                &gaps[gaps.len().saturating_sub(4)..],
                draw.calls,
                draw.max_us,
                pump.calls,
                pump.max_us
            );
        }
        capture_overlay(b.host(), &format!("stream-{name}-{index}"));
    }
    println!("LOG {}", b.js("(window.__log||[]).join('\\n   ')"));
    println!("MiB {:?}", process_counters().map(|n| n / 1048576));
}
