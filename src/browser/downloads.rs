use libservo::WebViewId;
use net::wisp_downloads::{Download, Resume};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    runtime::Runtime,
    sync::{OwnedSemaphorePermit, Semaphore, oneshot, watch},
    task::JoinHandle,
};
use url::Url;

type Body = tokio::sync::mpsc::Receiver<io::Result<bytes::Bytes>>;

/// What a request gives: the content, its size, and how to ask for the rest later.
type Source = (Body, Option<u64>, Option<Resume>);

#[derive(Clone, Debug)]
pub enum State {
    /// The page has already started several downloads.
    Asking,
    Queued,
    Running(u64, Option<u64>),
    /// By the user, or because the connection broke for the given reason.
    Paused(u64, Option<u64>, Option<String>),
    Saving,
    Done(PathBuf),
    Failed(String),
    Cancelled,
}
pub struct Job {
    pub name: String,
    /// The host the file came from.
    pub source: String,
    allow: Option<oneshot::Sender<()>>,
    state: Arc<Mutex<State>>,
    hold: watch::Sender<bool>,
    task: JoinHandle<()>,
}
impl Job {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    pub fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        // Once publication starts, never label a completed file cancelled.
        if matches!(
            *state,
            State::Asking | State::Queued | State::Running(..) | State::Paused(..)
        ) {
            *state = State::Cancelled;
            self.task.abort();
        }
    }
    pub fn pause(&self) {
        self.hold.send_replace(true);
    }
    pub fn resume(&self) {
        self.hold.send_replace(false);
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub struct Downloads {
    pub jobs: Vec<Job>,
    pub notice: Option<String>,
    /// Where files go, if the user chose a folder.
    pub folder: Option<PathBuf>,
    slots: Arc<Semaphore>,
    recent: Vec<(Instant, Option<WebViewId>)>,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            jobs: vec![],
            notice: None,
            folder: None,
            slots: Arc::new(Semaphore::new(PARALLEL)),
            recent: vec![],
        }
    }
}

fn public_link(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
}

fn filename(url: &Url, mime: Option<&str>) -> String {
    let last = url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .filter(|_| url.has_host())
        .unwrap_or("");
    let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    safe_name(&decoded, mime)
}

/// Make an untrusted name safe to create in the download folder.
fn safe_name(raw: &str, mime: Option<&str>) -> String {
    // Directories, drives and alternate data streams never survive, and bidi
    // controls cannot disguise an extension.
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base
        .chars()
        .map(|c| {
            let hidden = c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
            if hidden || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.chars().count() <= 16 => (stem, Some(ext)),
        _ => (clean, None),
    };
    let mut name: String = if stem.is_empty() {
        "download".into()
    } else {
        stem.chars().take(120).collect()
    };
    let device = name.split('.').next().unwrap_or("").trim_end();
    let device = device.to_ascii_uppercase();
    if matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (device.len() == 4
        && (device.starts_with("COM") || device.starts_with("LPT"))
        && device.as_bytes()[3].is_ascii_digit())
    {
        name.insert(0, '_');
    }
    let ext = ext.map(str::to_owned).or_else(|| {
        Some(
            match mime? {
                "application/pdf" => "pdf",
                "application/zip" | "application/x-zip-compressed" => "zip",
                "application/json" => "json",
                "application/msword" => "doc",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                    "pptx"
                }
                "text/plain" => "txt",
                "text/csv" => "csv",
                "text/html" => "html",
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/webp" => "webp",
                "image/gif" => "gif",
                "image/svg+xml" => "svg",
                "audio/mpeg" => "mp3",
                "video/mp4" => "mp4",
                _ if stem.is_empty() => "bin",
                _ => return None,
            }
            .to_owned(),
        )
    });
    if let Some(ext) = ext.or_else(|| stem.is_empty().then(|| "bin".into())) {
        name.push('.');
        name.push_str(&ext);
    }
    name
}

/// Simultaneous transfers. The others wait without reading their connection.
const PARALLEL: usize = 4;
const UNFINISHED: usize = 20;
/// Downloads a page can start in a row before the user has to agree.
const BURST: usize = 3;
const BURST_TIME: Duration = Duration::from_secs(10);

impl Downloads {
    /// The folder that new files go to.
    pub fn place(&self) -> Option<PathBuf> {
        self.folder.clone().or_else(dirs::download_dir)
    }
    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| !job.task.is_finished())
            .count()
    }

    fn room(&mut self) -> bool {
        self.notice = None;
        if self.active_count() >= UNFINISHED {
            self.notice = Some(format!("已有 {UNFINISHED} 個下載尚未完成，請稍後再試"));
            return false;
        }
        if self.jobs.len() >= 50
            && let Some(i) = self.jobs.iter().position(|j| j.task.is_finished())
        {
            self.jobs.remove(i);
        }
        true
    }

    fn push(
        &mut self,
        runtime: &Runtime,
        name: String,
        source: String,
        gate: Option<oneshot::Receiver<()>>,
        allow: Option<oneshot::Sender<()>>,
        transfer: impl Future<Output = io::Result<Source>> + Send + 'static,
    ) {
        let state = Arc::new(Mutex::new(if gate.is_some() {
            State::Asking
        } else {
            State::Queued
        }));
        let progress = state.clone();
        let output = name.clone();
        let slots = self.slots.clone();
        let folder = self.folder.clone();
        let (hold, held) = watch::channel(false);
        let task = runtime.spawn(async move {
            let result = async {
                if let Some(gate) = gate {
                    gate.await.map_err(|_| io::ErrorKind::Interrupted)?;
                }
                let slot = slots
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(io::Error::other)?;
                let (body, total, resume) = transfer.await?;
                {
                    let mut current = progress.lock().unwrap();
                    if matches!(*current, State::Cancelled) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    *current = State::Running(0, total);
                }
                let transfer = Transfer {
                    body: Some(body),
                    total,
                    resume,
                    held,
                    slots,
                    slot: Some(slot),
                    done: 0,
                    state: &progress,
                };
                receive(transfer, folder, output).await
            }
            .await;
            let mut current = progress.lock().unwrap();
            if !matches!(*current, State::Cancelled) {
                *current = match result {
                    Ok(path) => State::Done(path),
                    Err(e) => State::Failed(e.to_string()),
                };
            }
        });
        self.jobs.push(Job {
            name,
            source,
            allow,
            state,
            hold,
            task,
        });
    }

    /// Fetch a public link without a page, for tabs that Servo does not show.
    pub fn start(&mut self, runtime: &Runtime, url: Url) {
        if !public_link(&url) {
            self.notice = Some("僅支援不含帳密的 HTTP 或 HTTPS 連結".into());
            return;
        }
        if self.room() {
            let source = url.host_str().unwrap_or("").to_owned();
            self.push(
                runtime,
                filename(&url, None),
                source,
                None,
                None,
                request(url),
            );
        }
    }

    /// Save a response that Servo handed over.
    pub fn accept(&mut self, runtime: &Runtime, download: Download) {
        if !self.room() {
            return;
        }
        // A blob URL contains the origin that created it.
        let creator = Url::parse(download.url.path()).ok();
        let host = [Some(&download.url), creator.as_ref()]
            .into_iter()
            .flatten()
            .find_map(Url::host_str);
        let source = host.unwrap_or("此網頁").to_owned();
        let mime = download.mime.as_deref();
        let name = match &download.name {
            Some(name) => safe_name(name, mime),
            None => filename(&download.url, mime),
        };
        let (mut gate, mut allow) = (None, None);
        if !download.requested {
            let now = Instant::now();
            self.recent
                .retain(|(when, _)| now.duration_since(*when) < BURST_TIME);
            let same = |view: &Option<WebViewId>| *view == download.webview;
            let asking = self.recent.iter().filter(|(_, view)| same(view)).count() >= BURST;
            self.recent.push((now, download.webview));
            if asking {
                let (sender, receiver) = oneshot::channel();
                (gate, allow) = (Some(receiver), Some(sender));
            }
        }
        let Download {
            body,
            total,
            downgraded,
            resume,
            ..
        } = download;
        self.push(runtime, name, source, gate, allow, async move {
            if downgraded {
                return Err(io::Error::other("已阻擋：安全網頁中的不安全連線"));
            }
            Ok((body, total, resume))
        });
    }

    /// The user agreed to a page starting several downloads.
    pub fn allow(&mut self) {
        for job in &mut self.jobs {
            if let Some(allow) = job.allow.take() {
                let mut state = job.state.lock().unwrap();
                if matches!(*state, State::Asking) {
                    *state = State::Queued;
                    let _ = allow.send(());
                }
            }
        }
    }
}

fn network_error(err: reqwest::Error) -> io::Error {
    io::Error::other(err.without_url())
}

fn client(redirect: reqwest::redirect::Policy) -> io::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .redirect(redirect)
        .build()
        .map_err(network_error)
}

async fn request(url: Url) -> io::Result<Source> {
    let client = client(reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 8
            || !public_link(attempt.url())
            || (attempt
                .previous()
                .last()
                .is_some_and(|u| u.scheme() == "https")
                && attempt.url().scheme() != "https")
        {
            attempt.stop()
        } else {
            attempt.follow()
        }
    }))?;
    let response = client.get(url).send().await.map_err(network_error)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(io::Error::other(format!("HTTP {}", response.status())));
    }
    let total = response.content_length();
    let resume = Resume::new(
        response.url().clone(),
        &reqwest::header::HeaderMap::new(),
        response.headers(),
    );
    Ok((stream(response), total, resume))
}

/// Ask for everything from `at` on. The server has to confirm that it is the same file.
async fn rest(source: &Resume, at: u64, total: Option<u64>) -> io::Result<Body> {
    use reqwest::header::{CONTENT_RANGE, IF_RANGE, RANGE};
    let changed = || io::Error::other("伺服器上的檔案已變更，或不支援續傳。請重新下載");
    // The headers can hold cookies, so they never follow a redirect.
    let client = client(reqwest::redirect::Policy::none())?;
    let response = client
        .get(source.url.clone())
        .headers(source.headers.clone())
        .header(RANGE, format!("bytes={at}-"))
        .header(IF_RANGE, source.validator.clone())
        .send()
        .await
        .map_err(network_error)?;
    if response.status().is_server_error() {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(changed());
    }
    let range = response.headers().get(CONTENT_RANGE);
    let range = range.and_then(|value| value.to_str().ok()).unwrap_or("");
    let (span, size) = range
        .strip_prefix("bytes ")
        .and_then(|range| range.split_once('/'))
        .ok_or_else(changed)?;
    let begins = span.split_once('-').and_then(|(from, _)| from.parse().ok());
    let same = size == "*" || total.is_none_or(|total| size.parse() == Ok(total));
    if begins != Some(at) || !same {
        return Err(changed());
    }
    Ok(stream(response))
}

fn stream(mut response: reqwest::Response) -> Body {
    let (sender, body) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(chunk) = response.chunk().await.map_err(network_error).transpose() {
            let failed = chunk.is_err();
            if sender.send(chunk).await.is_err() || failed {
                break;
            }
        }
    });
    body
}

/// How often a broken connection is replaced without asking.
const RETRIES: u32 = 4;

struct Transfer<'a> {
    /// Nothing while paused, if the rest can be requested later.
    body: Option<Body>,
    total: Option<u64>,
    resume: Option<Resume>,
    held: watch::Receiver<bool>,
    slots: Arc<Semaphore>,
    slot: Option<OwnedSemaphorePermit>,
    done: u64,
    state: &'a Mutex<State>,
}

impl Transfer<'_> {
    fn show(&self, state: State) -> io::Result<()> {
        let mut current = self.state.lock().unwrap();
        if matches!(*current, State::Cancelled) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        *current = state;
        Ok(())
    }
    /// Wait until the user wants to go on.
    async fn wait(&mut self, reason: Option<String>) -> io::Result<()> {
        self.show(State::Paused(self.done, self.total, reason))?;
        if self.resume.is_some() {
            self.body = None;
        }
        // Others may use the time.
        self.slot = None;
        self.held
            .wait_for(|held| !held)
            .await
            .map_err(|_| io::ErrorKind::Interrupted)?;
        self.show(State::Queued)?;
        let slot = self.slots.clone().acquire_owned().await;
        self.slot = Some(slot.map_err(io::Error::other)?);
        self.show(State::Running(self.done, self.total))
    }
    /// The next piece. Nothing at the end of the file.
    async fn next(&mut self) -> io::Result<Option<bytes::Bytes>> {
        let mut failures = 0;
        loop {
            if *self.held.borrow_and_update() {
                self.wait(None).await?;
                failures = 0;
            }
            let result = match &mut self.body {
                Some(body) => {
                    tokio::select! {
                        biased;
                        _ = self.held.changed() => continue,
                        chunk = body.recv() => chunk.transpose(),
                    }
                }
                None => {
                    let source = self.resume.as_ref().ok_or(io::ErrorKind::Interrupted)?;
                    match rest(source, self.done, self.total).await {
                        Ok(body) => {
                            self.body = Some(body);
                            continue;
                        }
                        Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => Err(e),
                        // The server answered, and asking again would not help.
                        Err(e) if e.get_ref().is_some_and(|e| !e.is::<reqwest::Error>()) => {
                            return Err(e);
                        }
                        Err(e) => Err(e),
                    }
                }
            };
            let short = || io::Error::new(io::ErrorKind::UnexpectedEof, "連線提早中斷");
            let error = match result {
                Ok(Some(chunk)) => {
                    self.done += chunk.len() as u64;
                    self.show(State::Running(self.done, self.total))?;
                    return Ok(Some(chunk));
                }
                Ok(None) if self.total.is_none_or(|total| total == self.done) => return Ok(None),
                Ok(None) => short(),
                Err(e) => e,
            };
            if self.resume.is_none() || self.total.is_some_and(|total| self.done > total) {
                return Err(error);
            }
            self.body = None;
            if failures == RETRIES {
                // Keep what is there until the user tries again or gives up.
                self.held_by_failure(error.to_string()).await?;
                failures = 0;
                continue;
            }
            tokio::time::sleep(Duration::from_millis(500 << failures)).await;
            failures += 1;
        }
    }
    async fn held_by_failure(&mut self, reason: String) -> io::Result<()> {
        self.show(State::Paused(self.done, self.total, Some(reason)))?;
        self.slot = None;
        // Any press of the button counts, also when nothing was held.
        self.held.borrow_and_update();
        self.held
            .changed()
            .await
            .map_err(|_| io::ErrorKind::Interrupted)?;
        self.wait(None).await
    }
}

async fn receive(
    mut from: Transfer<'_>,
    folder: Option<PathBuf>,
    name: String,
) -> io::Result<PathBuf> {
    // The first item decides whether there is anything to save at all.
    let mut next = from.next().await?;
    // A folder on a drive that is gone must not lose the file.
    let dir = folder
        .filter(|dir| std::fs::create_dir_all(dir).is_ok())
        .or_else(dirs::download_dir)
        .ok_or_else(|| io::Error::other("找不到下載資料夾"))?;
    #[cfg(test)]
    let dir = std::env::var_os("WISP_TEST_DOWNLOADS").map_or(dir, PathBuf::from);
    tokio::fs::create_dir_all(&dir).await?;
    let temp = tempfile::Builder::new()
        .prefix(".wisp-")
        .suffix(".part")
        .tempfile_in(&dir)?;
    let (handle, path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(handle);
    while let Some(chunk) = next {
        file.write_all(&chunk).await?;
        next = from.next().await?;
    }
    file.flush().await?;
    drop(file);
    from.show(State::Saving)?;
    tokio::task::spawn_blocking(move || publish(path, &dir, &name)).await?
}

fn publish(mut temp: tempfile::TempPath, dir: &Path, name: &str) -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        let mut zone = temp.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        std::fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
    }
    let path = Path::new(name);
    let stem = path.file_stem().unwrap().to_string_lossy();
    let ext = path
        .extension()
        .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    for i in 0..1000 {
        let target = if i == 0 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({i}){ext}"))
        };
        match temp.persist_noclobber(&target) {
            Ok(()) => return Ok(target),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.path,
            Err(e) => return Err(e.error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsafe_names_and_urls() {
        for (raw, expected) in [
            ("", "download.bin"),
            ("aux.txt", "_aux.txt"),
            ("COM1", "_COM1"),
            ("a:b", "a_b"),
            ("pic.png", "pic.png"),
        ] {
            assert_eq!(
                filename(
                    &Url::parse(&format!("https://example.org/{raw}?private")).unwrap(),
                    None
                ),
                expected
            );
        }
        for (raw, mime, expected) in [
            ("../../evil.exe", None, "evil.exe"),
            ("C:\\Windows\\a.txt", None, "a.txt"),
            ("季報 第1季.xlsx", None, "季報 第1季.xlsx"),
            ("photo\u{202e}gnp.exe", None, "photo_gnp.exe"),
            ("a.txt:hidden", None, "a.txt_hidden"),
            ("nul", Some("application/pdf"), "_nul.pdf"),
            ("report", Some("application/pdf"), "report.pdf"),
            (" .. ", Some("image/png"), "download.png"),
        ] {
            assert_eq!(safe_name(raw, mime), expected);
        }
        let long = safe_name(&format!("{}.pdf", "長".repeat(400)), None);
        assert_eq!(long.chars().count(), 124);
        for raw in ["file:///a", "data:,abc", "https://a:b@example.org/"] {
            assert!(!public_link(&Url::parse(raw).unwrap()));
        }
    }
    /// A server that breaks the first connection and can continue.
    fn server(content: Vec<u8>, ranges: bool, breaks: usize) -> (u16, Arc<Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut left = breaks;
            for mut socket in listener.incoming().flatten() {
                let (mut from, mut head) = (0, String::new());
                for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                    if line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(range) = lower.strip_prefix("range: bytes=") {
                        from = range.trim_end_matches('-').parse().unwrap();
                    }
                    if lower.starts_with("range") || lower.starts_with("if-range") {
                        head += &format!("{line};");
                    }
                }
                log.lock().unwrap().push(head);
                let total = content.len();
                let part = &content[from..];
                let status = if from > 0 {
                    format!(
                        "206 Partial Content\r\nContent-Range: bytes {from}-{}/{total}",
                        total - 1
                    )
                } else {
                    "200 OK".into()
                };
                let extra = if ranges {
                    "Accept-Ranges: bytes\r\nETag: \"v1\"\r\n"
                } else {
                    ""
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                    part.len()
                );
                let end = if left > 0 {
                    left -= 1;
                    part.len() / 3
                } else {
                    part.len()
                };
                for piece in part[..end].chunks(20_000) {
                    if socket.write_all(piece).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        (port, seen)
    }
    #[test]
    fn pausing_and_broken_connections() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let content: Vec<u8> = (0..3_000_000u32).map(|n| (n * 31 % 251) as u8).collect();
        let until = |job: &Job, what: &str, done: &dyn Fn(&State) -> bool| {
            let begin = Instant::now();
            while !done(&job.state()) {
                assert!(begin.elapsed().as_secs() < 20, "{what}: {:?}", job.state());
                std::thread::sleep(Duration::from_millis(3));
            }
        };
        let mut all = Downloads {
            folder: Some(dir.path().to_owned()),
            ..Default::default()
        };
        // Every connection breaks twice, once the server can go on and once not.
        for (n, (ranges, breaks)) in [(true, 2), (true, 0), (false, 0), (false, 1)]
            .into_iter()
            .enumerate()
        {
            let (port, seen) = server(content.clone(), ranges, breaks);
            let url = format!("http://127.0.0.1:{port}/file{n}.bin");
            all.start(&runtime, Url::parse(&url).unwrap());
            let job = &all.jobs[n];
            if breaks == 0 {
                until(
                    job,
                    "running",
                    &|s| matches!(s, State::Running(n, _) if *n > 100_000),
                );
                job.pause();
                until(job, "paused", &|s| matches!(s, State::Paused(_, _, None)));
                let State::Paused(before, ..) = job.state() else {
                    unreachable!()
                };
                std::thread::sleep(Duration::from_millis(120));
                assert!(matches!(job.state(), State::Paused(now, ..) if now == before));
                assert_eq!(all.slots.available_permits(), PARALLEL);
                job.resume();
            }
            until(job, "end", &|s| {
                matches!(s, State::Done(_) | State::Failed(_))
            });
            match job.state() {
                State::Done(path) => {
                    assert!(ranges || breaks == 0);
                    assert!(std::fs::read(path).unwrap() == content);
                }
                State::Failed(_) => assert!(!ranges && breaks > 0),
                other => panic!("{other:?}"),
            }
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), if ranges { breaks.max(1) + 1 } else { 1 });
            if ranges {
                let last = seen.last().unwrap().to_ascii_lowercase();
                assert!(last.contains("range: bytes=") && last.contains("if-range: \"v1\""));
            }
        }
        let left = dir.path().read_dir().unwrap().flatten();
        assert_eq!(
            left.filter(|f| f.file_name().to_string_lossy().ends_with(".part"))
                .count(),
            0
        );
        let job = &all.jobs[0];
        job.pause();
        job.cancel();
        assert!(matches!(job.state(), State::Done(_)));
    }
    #[test]
    fn never_overwrites() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let original = dir.path().join("report.pdf");
        std::fs::write(&original, b"keep")?;
        let temp = tempfile::NamedTempFile::new_in(dir.path())?.into_temp_path();
        let saved = publish(temp, dir.path(), "report.pdf")?;
        assert_eq!(saved, dir.path().join("report (1).pdf"));
        assert_eq!(std::fs::read(original)?, b"keep");
        Ok(())
    }
}
