//! Phase 14 desktop acceptance: lost connections and incomplete files.
use super::login::Browser;
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const PAGE: &str = "<!doctype html><title>net</title><script>
const load = src => new Promise(done => {
  const s = document.createElement('script');
  s.src = src; s.onload = () => done('load'); s.onerror = () => done('error');
  document.head.append(s);
});
(async () => {
  const ids = new Set();
  for (let i = 0; i < 6; i++) {
    ids.add(await (await fetch('/packed?' + i)).text());
    await new Promise(r => setTimeout(r, 150));
  }
  const half = await load('/half.js');
  const again = await load('/half.js');
  const lost = await load('/lost.js');
  const post = await fetch('/post', { method: 'POST', body: 'x' }).then(() => 'ok', () => 'error');
  document.title = [ids.size, half, again, window.ran || 'none', lost, window.lost, post].join(' ');
})();
</script>";

/// An uncompressed gzip member.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    let length = data.len() as u16;
    let mut out = vec![31, 139, 8, 0, 0, 0, 0, 0, 0, 255, 1];
    out.extend(length.to_le_bytes());
    out.extend((!length).to_le_bytes());
    out.extend(data);
    out.extend((!crc).to_le_bytes());
    out.extend(u32::from(length).to_le_bytes());
    out
}

#[derive(Default)]
struct Seen {
    lost: AtomicUsize,
    posts: AtomicUsize,
}

fn serve(stream: TcpStream, id: usize, seen: &Seen) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut stream = stream;
    let answer = |stream: &mut TcpStream, kind: &str, body: &str| {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    loop {
        let mut first = String::new();
        if reader.read_line(&mut first).ok()? == 0 {
            return None;
        }
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).ok()?;
            if line.trim().is_empty() {
                break;
            }
        }
        let path = first.split(' ').nth(1)?;
        if path.starts_with("/packed") {
            let body = gzip(id.to_string().as_bytes());
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\n\
                 Content-Encoding: gzip\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                body.len()
            )
            .ok()?;
            stream.write_all(&body).ok()?;
            stream.write_all(b"\r\n").ok()?;
            // The end of the message follows later than the end of the data.
            std::thread::sleep(Duration::from_millis(40));
            stream.write_all(b"0\r\n\r\n").ok()?;
        } else if path == "/half.js" {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\n\
                 Cache-Control: max-age=600\r\nContent-Length: 900\r\n\r\nwindow.ran = 'half';\n"
            )
            .ok()?;
            std::thread::sleep(Duration::from_millis(40));
            return None;
        } else if path == "/lost.js" {
            if seen.lost.fetch_add(1, Ordering::SeqCst) == 0 {
                return None;
            }
            answer(&mut stream, "text/javascript", "window.lost = 'found';").ok()?;
        } else if path == "/post" {
            seen.posts.fetch_add(1, Ordering::SeqCst);
            return None;
        } else {
            answer(&mut stream, "text/html", PAGE).ok()?;
        }
    }
}

#[test]
#[ignore = "needs a desktop and WGL"]
fn phase14_network() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let seen = Arc::new(Seen::default());
    let shared = seen.clone();
    std::thread::spawn(move || {
        for (id, stream) in listener.incoming().flatten().enumerate() {
            let seen = shared.clone();
            std::thread::spawn(move || serve(stream, id, &seen));
        }
    });
    let mut browser = Browser::open(&url);
    // One connection for all packed files; half a script never runs and is not cached;
    // a lost request is sent again, but never a POST.
    browser.title("1 error error none load found error");
    assert_eq!(seen.lost.load(Ordering::SeqCst), 2);
    assert_eq!(seen.posts.load(Ordering::SeqCst), 1);
}
