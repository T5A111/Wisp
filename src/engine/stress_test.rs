//! Phase 9H: pages are opened and closed for a long time. Memory, handles and
//! threads after closing must not keep growing. WISP_STRESS sets the rounds.
use super::footprint::{idle_cpu, threads, usage};
use super::login::Browser;
use super::*;
use std::io::{Read, Write};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessHandleCount(process: isize, count: *mut u32) -> i32;
}

const ANIMATED: &str = "<title>animated</title><style>i{position:absolute;width:80px;height:80px;background:#38f;animation:m 1s infinite alternate}@keyframes m{to{transform:translate(600px,300px) rotate(90deg)}}</style><canvas id=c width=800 height=400></canvas><script>for(let i=0;i<20;i++){const e=document.createElement('i');e.style.top=i*20+'px';e.style.animationDelay=-i/7+'s';document.body.append(e)}const x=c.getContext('2d');let n=0;(function f(){x.fillStyle=`hsl(${n++},80%,60%)`;x.fillRect(n%800,0,40,400);requestAnimationFrame(f)})()</script>";
const LARGE: &str = "<title>large</title><style>.r:hover{color:red}</style><script>for(let i=0;i<4000;i++){const d=document.createElement('div');d.className='r';d.textContent='第 '+i+' 列 some text';d.onclick=()=>d.remove();document.body.append(d)}window.keep=Array.from({length:2e5},(_,i)=>({i}));setInterval(()=>document.body.firstElementChild.textContent=Date.now(),50)</script>";
const VIDEO: &str = "<title>video</title><video src=/clip autoplay muted loop></video>";

/// Pictures that no cache has seen before, so that each round decodes them.
fn picture(seed: u32) -> Vec<u8> {
    let image = libservo::RgbaImage::from_fn(640, 480, |x, y| {
        image::Rgba([(x ^ y) as u8, (seed * 37) as u8, (x + seed) as u8, 255])
    });
    let mut out = std::io::Cursor::new(vec![]);
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn serve() -> u16 {
    let clip = std::sync::Arc::new(std::fs::read("target/phase13-clip.mp4").unwrap_or_default());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let clip = clip.clone();
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let Ok(n) = stream.read(&mut request) else {
                    return;
                };
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let (kind, body) = match path.split('/').nth(1).unwrap_or_default() {
                    "pictures" => {
                        let round = path.rsplit('/').next().unwrap();
                        let list: String = (0..12)
                            .map(|i| format!("<img src=/picture/{round}/{i}>"))
                            .collect();
                        (
                            "text/html",
                            format!("<title>pictures</title>{list}").into_bytes(),
                        )
                    }
                    "picture" => {
                        let mut parts = path.rsplit('/').flat_map(|n| n.parse::<u32>());
                        let (i, round) = (parts.next().unwrap(), parts.next().unwrap());
                        ("image/png", picture(round * 12 + i))
                    }
                    "animated" => ("text/html", ANIMATED.into()),
                    "large" => ("text/html; charset=utf-8", LARGE.into()),
                    "video" => ("text/html", VIDEO.into()),
                    "clip" => ("video/mp4", clip.to_vec()),
                    "document" => ("application/pdf", super::pdf::document(20).into_bytes()),
                    _ => ("text/html", b"<title>rest</title>rest".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            });
        }
    });
    port
}

fn spin(b: &mut Browser, ms: u64) {
    let start = Instant::now();
    b.wait("spin", |_| start.elapsed() > Duration::from_millis(ms));
}

#[test]
#[ignore = "Phase 9H: long run, several minutes"]
fn phase9h_stress() {
    let rounds: u32 = std::env::var("WISP_STRESS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3);
    let base = format!("http://127.0.0.1:{}", serve());
    let mut b = Browser::open(&format!("{base}/rest"));
    b.title("rest");
    let first = b.host().tabs.active;
    let mut rows = vec![];
    println!("round ws private_ws commit handles threads idle_cpu%");
    for round in 0..=rounds {
        if round > 0 {
            for name in ["pictures", "animated", "large", "video", "document"] {
                let url = Url::parse(&format!("{base}/{name}/{round}")).unwrap();
                b.host().action(Action::OpenUrl(url));
                let title = match name {
                    "document" => round.to_string(),
                    _ => name.to_owned(),
                };
                b.title(&title);
                spin(&mut b, 700);
                b.run("scrollTo(0,3000)");
                spin(&mut b, 300);
            }
            let open: Vec<u64> = b.host().tabs.items.iter().map(|tab| tab.id).collect();
            for id in &open {
                b.host().action(Action::Select(*id));
                spin(&mut b, 100);
            }
            for id in open.into_iter().filter(|id| *id != first) {
                b.host().action(Action::CloseTab(id));
            }
            assert_eq!(b.host().tabs.items.len(), 1);
            b.host().tabs.closed.clear();
        }
        spin(&mut b, 2500);
        let start = (Instant::now(), idle_cpu());
        spin(&mut b, 1500);
        let cpu = (idle_cpu() - start.1) / start.0.elapsed().as_millis() as f64 * 100.;
        let mut handles = 0;
        // SAFETY: The pseudo handle is valid and the count outlives the call.
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles) };
        let [ws, private, commit] = usage();
        let threads = threads().len();
        println!("{round} {ws:.0} {private:.0} {commit:.0} {handles} {threads} {cpu:.1}");
        rows.push([private, commit, handles as f64, threads as f64]);
    }
    if rounds < 20 {
        return;
    }
    // The first quarter fills caches. Compare the later ones with each other.
    let quarter = rows.len() / 4;
    let middle = |rows: &[[f64; 4]], i: usize| {
        let mut values: Vec<f64> = rows.iter().map(|row| row[i]).collect();
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    for (i, name) in ["private", "commit", "handles", "threads"]
        .iter()
        .enumerate()
    {
        let early = middle(&rows[quarter..quarter * 2], i);
        let late = middle(&rows[rows.len() - quarter..], i);
        println!("{name}: {early:.0} -> {late:.0}");
        assert!(late < early * 1.15 + 5., "{name} keeps growing");
    }
}
