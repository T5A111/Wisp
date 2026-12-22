use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, runtime::Runtime, task::JoinHandle};
use url::Url;

#[derive(Clone)]
pub enum State {
    Running(u64, Option<u64>),
    Saving,
    Done(PathBuf),
    Failed(String),
    Cancelled,
}
pub struct Job {
    pub name: String,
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
        if matches!(*state, State::Running(..)) {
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

#[derive(Default)]
pub struct Downloads {
    pub jobs: Vec<Job>,
    pub notice: Option<String>,
}

fn public_link(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
}

fn filename(url: &Url) -> String {
    // Treat path segments as untrusted. Never interpret a server-supplied
    // directory, drive, alternate data stream, device name or bidi control.
    let raw = url
        .path_segments()
        .and_then(|mut p| p.next_back())
        .unwrap_or("");
    let mut name: String = raw
        .chars()
        .take(160)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    name = name.trim_matches('.').to_string();
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.is_empty() || raw.len() > 160 {
        return "download.bin".into();
    }
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        name.insert(0, '_');
    }
    name
}

impl Downloads {
    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| !job.task.is_finished())
            .count()
    }

    pub fn start(&mut self, runtime: &Runtime, url: Url) {
        self.notice = None;
        if !public_link(&url) {
            self.notice = Some("僅支援不含帳密的 HTTP 或 HTTPS 連結".into());
            return;
        }
        if self.active_count() >= 4 {
            self.notice = Some("已有四個下載進行中，請稍後再試".into());
            return;
        }
        if self.jobs.len() >= 50
            && let Some(i) = self.jobs.iter().position(|j| j.task.is_finished())
        {
            self.jobs.remove(i);
        }
        let name = filename(&url);
        let state = Arc::new(Mutex::new(State::Running(0, None)));
        let progress = state.clone();
        let output = name.clone();
        let task = runtime.spawn(async move {
            let result = transfer(url, output, &progress).await;
            let mut current = progress.lock().unwrap();
            if !matches!(*current, State::Cancelled) {
                *current = match result {
                    Ok(path) => State::Done(path),
                    Err(e) => State::Failed(e.to_string()),
                };
            }
        });
        self.jobs.push(Job { name, state, task });
    }
}

fn network_error(err: reqwest::Error) -> io::Error {
    io::Error::other(err.without_url())
}

async fn transfer(url: Url, name: String, state: &Mutex<State>) -> io::Result<PathBuf> {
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
    let dir = dirs::download_dir().ok_or_else(|| io::Error::other("找不到下載資料夾"))?;
    tokio::fs::create_dir_all(&dir).await?;
    let temp = tempfile::Builder::new()
        .prefix(".wisp-")
        .suffix(".part")
        .tempfile_in(&dir)?;
    let (handle, path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(handle);
    let total = response.content_length();
    let mut done = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        let mut current = state.lock().unwrap();
        if matches!(*current, State::Cancelled) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        *current = State::Running(done, total);
    }
    if total.is_some_and(|n| n != done) {
        return Err(io::ErrorKind::UnexpectedEof.into());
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
                filename(&Url::parse(&format!("https://example.org/{raw}?private")).unwrap()),
                expected
            );
        }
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
