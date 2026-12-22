//! A second start of Wisp, for example by a link in another program, hands its address
//! to the window that is already open.
use crate::engine::delegate::Event;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::oneshot;
use url::Url;
use winit::event_loop::EventLoopProxy;

const LIMIT: usize = 16_384;
const ANSWER: &[u8] = b"ok";

fn name(process: u32) -> String {
    format!(r"\\.\pipe\wisp-window-{process}")
}

/// Only addresses that any program may open. Nothing else is accepted from outside.
fn address(line: &[u8]) -> Option<Url> {
    let url = Url::parse(std::str::from_utf8(line).ok()?.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then_some(url)
}

/// Windows lets only this user, administrators and the system write to the pipe.
pub fn listen(runtime: &tokio::runtime::Runtime, proxy: EventLoopProxy<Event>) -> io::Result<()> {
    let name = name(std::process::id());
    let _inside = runtime.enter();
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)?;
    runtime.spawn(async move {
        loop {
            if server.connect().await.is_err() {
                return;
            }
            let Ok(next) = ServerOptions::new().create(&name) else {
                return;
            };
            let client = std::mem::replace(&mut server, next);
            let proxy = proxy.clone();
            tokio::spawn(async move {
                let answer = receive(client, proxy);
                let _ = tokio::time::timeout(Duration::from_secs(20), answer).await;
            });
        }
    });
    Ok(())
}

async fn receive(mut client: NamedPipeServer, proxy: EventLoopProxy<Event>) -> io::Result<()> {
    let mut line = vec![];
    while !line.ends_with(b"\n") {
        if line.len() >= LIMIT || client.read_buf(&mut line).await? == 0 {
            return Ok(());
        }
    }
    let (done, taken) = oneshot::channel();
    if proxy.send_event(Event::Open(address(&line), done)).is_ok()
        // A window that closes instead never answers.
        && taken.await.is_ok()
    {
        client.write_all(ANSWER).await?;
        client.flush().await?;
        // Leave the answer there until it was read.
        let _ = client.read(&mut [0]).await;
    }
    Ok(())
}

/// Give an address to the window of another process, or only ask whether it stays open.
/// Returns whether that window took it.
pub fn deliver(process: u32, url: Option<&Url>) -> bool {
    let line = format!("{}\n", url.map_or("", Url::as_str));
    if line.len() > LIMIT {
        return false;
    }
    let (sender, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(talk(process, line.as_bytes()).unwrap_or(false));
    });
    // A window that is this busy will still get to it. Opening twice would be worse.
    answer.recv_timeout(Duration::from_secs(15)).unwrap_or(true)
}

fn talk(process: u32, line: &[u8]) -> io::Result<bool> {
    const BUSY: i32 = 231;
    const IDENTIFICATION: u32 = 0x1_0000;
    let begin = Instant::now();
    let mut pipe = loop {
        let opened = std::fs::File::options()
            .read(true)
            .write(true)
            .security_qos_flags(IDENTIFICATION)
            .open(name(process));
        match opened {
            Err(e) if e.raw_os_error() == Some(BUSY) && begin.elapsed().as_secs() < 5 => {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => break other?,
        }
    };
    pipe.write_all(line)?;
    let mut answer = [0; 2];
    pipe.read_exact(&mut answer)?;
    Ok(answer == ANSWER)
}

#[test]
fn only_web_addresses_come_from_outside() {
    assert!(address(b"https://example.org/a?b\n").is_some());
    for bad in [
        "",
        "\n",
        "file:///C:/a",
        "javascript:alert(1)",
        "data:,a",
        "--private",
        "C:\\a",
    ] {
        assert!(address(bad.as_bytes()).is_none(), "{bad}");
    }
}
