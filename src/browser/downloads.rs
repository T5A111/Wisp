use libservo::WebViewId;
use net::wisp_downloads::Download;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    runtime::Runtime,
    sync::{Semaphore, oneshot},
    task::JoinHandle,
};
use url::Url;

type Body = tokio::sync::mpsc::Receiver<io::Result<bytes::Bytes>>;

#[derive(Clone, Debug)]
pub enum State {
    /// The page has already started several downloads.
    Asking,
    Queued,
    Running(u64, Option<u64>),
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
    task: JoinHandle<()>,
}
impl Job {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    pub fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        // Once publication starts, never label a completed file cancelled.
        if matches!(*state, State::Asking | State::Queued | State::Running(..)) {
            *state = State::Cancelled;
            self.task.abort();
        }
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
    slots: Arc<Semaphore>,
    recent: Vec<(Instant, Option<WebViewId>)>,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            jobs: vec![],
            notice: None,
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
        transfer: impl Future<Output = io::Result<(Body, Option<u64>)>> + Send + 'static,
    ) {
        let state = Arc::new(Mutex::new(if gate.is_some() {
            State::Asking
        } else {
            State::Queued
        }));
        let progress = state.clone();
        let output = name.clone();
        let slots = self.slots.clone();
        let task = runtime.spawn(async move {
            let result = async {
                if let Some(gate) = gate {
                    gate.await.map_err(|_| io::ErrorKind::Interrupted)?;
                }
                let _slot = slots.acquire_owned().await.map_err(io::Error::other)?;
                let (body, total) = transfer.await?;
                {
                    let mut current = progress.lock().unwrap();
                    if matches!(*current, State::Cancelled) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    *current = State::Running(0, total);
                }
                receive(body, total, output, &progress).await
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
            ..
        } = download;
        self.push(runtime, name, source, gate, allow, async move {
            if downgraded {
                return Err(io::Error::other("已阻擋：安全網頁中的不安全連線"));
            }
            Ok((body, total))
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

async fn request(url: Url) -> io::Result<(Body, Option<u64>)> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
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
        }))
        .build()
        .map_err(network_error)?;
    let mut response = client.get(url).send().await.map_err(network_error)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(io::Error::other(format!("HTTP {}", response.status())));
    }
    let total = response.content_length();
    let (sender, body) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(chunk) = response.chunk().await.map_err(network_error).transpose() {
            let failed = chunk.is_err();
            if sender.send(chunk).await.is_err() || failed {
                break;
            }
        }
    });
    Ok((body, total))
}

async fn receive(
    mut body: Body,
    total: Option<u64>,
    name: String,
    state: &Mutex<State>,
) -> io::Result<PathBuf> {
    // The first item decides whether there is anything to save at all.
    let mut next = body.recv().await.transpose()?;
    let dir = dirs::download_dir().ok_or_else(|| io::Error::other("找不到下載資料夾"))?;
    #[cfg(test)]
    let dir = std::env::var_os("WISP_TEST_DOWNLOADS").map_or(dir, PathBuf::from);
    tokio::fs::create_dir_all(&dir).await?;
    let temp = tempfile::Builder::new()
        .prefix(".wisp-")
        .suffix(".part")
        .tempfile_in(&dir)?;
    let (handle, path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(handle);
    let mut done = 0u64;
    while let Some(chunk) = next {
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        {
            let mut current = state.lock().unwrap();
            if matches!(*current, State::Cancelled) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            *current = State::Running(done, total);
        }
        next = body.recv().await.transpose()?;
    }
    if total.is_some_and(|n| n != done) {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "連線提早中斷，檔案不完整",
        ));
    }
    file.flush().await?;
    drop(file);
    {
        let mut current = state.lock().unwrap();
        if matches!(*current, State::Cancelled) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        *current = State::Saving;
    }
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
