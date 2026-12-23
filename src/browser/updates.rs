//! New versions of Wisp and of the ad rules. Both are fetched in the background. A new
//! version is only accepted with a signature of the key that never leaves the developer.
use super::install::{self, Place, number};
use crate::engine::delegate::Event;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Runtime;
use winit::event_loop::EventLoopProxy;

const SOURCE: &str = "https://github.com/T5A111/Wisp/releases/latest/download";
const KEY: &str = include_str!("../../assets/update-key.pub");
const RULES: &str = "https://easylist.to/easylist/easylist.txt";
const LIMIT: u64 = 1 << 30;
const AGAIN: Duration = Duration::from_secs(12 * 3600);
/// The list asks for this in its first lines.
const RULES_AGE: Duration = Duration::from_secs(4 * 86400);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    /// There is nothing newer.
    Newest,
    /// Percent of the new version.
    Loading(u64),
    Installing,
    /// This version is used after the next start.
    Ready(String),
    /// This version did not start here, so it is not installed again.
    Broken(String),
    Failed(String),
}

impl Status {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Loading(_) | Self::Installing)
    }
}

#[derive(Clone)]
pub struct Updates {
    status: Arc<Mutex<Status>>,
    /// The user wants new versions without asking.
    pub automatic: Arc<AtomicBool>,
    /// The ad rules are being fetched.
    pub rules: Arc<AtomicBool>,
}

#[derive(serde::Deserialize)]
struct Manifest {
    version: String,
    size: u64,
    sha256: String,
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.is_ascii() || text.len() % 2 != 0 {
        return None;
    }
    let pair = |i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok();
    (0..text.len()).step_by(2).map(pair).collect()
}

/// The description of a version, if it is signed.
fn verify(key: &str, text: &[u8], signature: &[u8]) -> Option<Manifest> {
    use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
    let signature = bytes(std::str::from_utf8(signature).ok()?)?;
    let key = UnparsedPublicKey::new(&ED25519, bytes(key)?);
    key.verify(text, &signature).ok()?;
    let manifest: Manifest = serde_json::from_slice(text).ok()?;
    number(&manifest.version)?;
    (manifest.size <= LIMIT && manifest.sha256.len() == 64).then_some(manifest)
}

fn client(plain: bool) -> io::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Wisp")
        .https_only(!plain)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(problem)
}
fn problem(error: reqwest::Error) -> io::Error {
    let text = if error.is_connect() || error.is_timeout() {
        "無法連線，稍後會再試".to_owned()
    } else {
        error.without_url().to_string()
    };
    io::Error::other(text)
}

async fn get(client: &reqwest::Client, url: &str) -> io::Result<reqwest::Response> {
    let response = client.get(url).send().await.map_err(problem)?;
    match response.status() {
        reqwest::StatusCode::OK => Ok(response),
        reqwest::StatusCode::NOT_FOUND => Err(io::Error::other("目前沒有可用的更新資訊")),
        other => Err(io::Error::other(format!("伺服器回應 {}", other.as_u16()))),
    }
}
async fn small(client: &reqwest::Client, url: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut response = get(client, url).await?;
    let mut out = vec![];
    while let Some(part) = response.chunk().await.map_err(problem)? {
        if out.len() + part.len() > limit {
            return Err(io::Error::other("伺服器的回應過長"));
        }
        out.extend_from_slice(&part);
    }
    Ok(out)
}

/// Keep the parts of the file while they arrive, and check them all at the end.
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    manifest: &Manifest,
    path: &Path,
    mut show: impl FnMut(u64),
) -> io::Result<()> {
    let mut response = get(client, url).await?;
    let mut file = tokio::fs::File::create(path).await?;
    let mut hash = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut done = 0;
    while let Some(part) = response.chunk().await.map_err(problem)? {
        done += part.len() as u64;
        if done > manifest.size {
            break;
        }
        hash.update(&part);
        file.write_all(&part).await?;
        show(done * 100 / manifest.size.max(1));
    }
    file.sync_data().await?;
    let same = bytes(&manifest.sha256).is_some_and(|sum| sum == hash.finish().as_ref());
    if done == manifest.size && same {
        Ok(())
    } else {
        Err(io::Error::other("下載的檔案不完整，稍後會再試"))
    }
}

impl Updates {
    pub fn new(automatic: bool) -> Self {
        Self {
            status: Arc::new(Mutex::new(Status::Idle)),
            automatic: Arc::new(automatic.into()),
            rules: Default::default(),
        }
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    fn set(&self, proxy: &EventLoopProxy<Event>, status: Status) {
        let mut now = self.status.lock().unwrap();
        if *now != status {
            *now = status;
            let _ = proxy.send_event(Event::Updated);
        }
    }

    /// Look from time to time, beginning when the first pages had time to load.
    pub fn watch(&self, runtime: &Runtime, proxy: EventLoopProxy<Event>, block: bool) {
        let this = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                if this.automatic.load(Ordering::Relaxed) {
                    this.check(&proxy).await;
                }
                if block && crate::engine::net_interceptor::rules_age() > Some(RULES_AGE) {
                    this.renew(&proxy).await;
                }
                tokio::time::sleep(AGAIN).await;
            }
        });
    }
    /// The user asks.
    pub fn ask(&self, runtime: &Runtime, proxy: EventLoopProxy<Event>) {
        let this = self.clone();
        runtime.spawn(async move { this.check(&proxy).await });
    }

    async fn check(&self, proxy: &EventLoopProxy<Event>) {
        let Some(place) = install::place() else {
            return;
        };
        {
            let mut now = self.status.lock().unwrap();
            if now.busy() || matches!(*now, Status::Ready(_)) {
                return;
            }
            *now = Status::Checking;
        }
        let _ = proxy.send_event(Event::Updated);
        let next = match self.update(place, proxy).await {
            Ok(status) => status,
            Err(e) => Status::Failed(e.to_string()),
        };
        self.set(proxy, next);
    }

    async fn update(&self, place: &Place, proxy: &EventLoopProxy<Event>) -> io::Result<Status> {
        // Another window may have installed it already.
        let newer = |version: &str| number(version) > number(&place.version);
        if let Some(version) = place.noted("current").filter(|version| newer(version)) {
            return Ok(Status::Ready(version));
        }
        // Another place changes nothing about the signature that is needed.
        let other = std::env::var("WISP_UPDATE_URL").ok();
        let source = other.as_deref().unwrap_or(SOURCE).trim_end_matches('/');
        let client = client(other.is_some())?;
        let text = small(&client, &format!("{source}/update.json"), 4096).await?;
        let signature = small(&client, &format!("{source}/update.sig"), 4096).await?;
        let manifest = verify(KEY, &text, &signature)
            .ok_or_else(|| io::Error::other("更新的簽章不正確，沒有安裝"))?;
        if !newer(&manifest.version) {
            return Ok(Status::Newest);
        }
        if place.noted("broken").as_ref() == Some(&manifest.version) {
            return Ok(Status::Broken(manifest.version));
        }
        let folder = place.root.join("updates");
        std::fs::create_dir_all(&folder)?;
        let lock = std::fs::File::create(folder.join("lock"))?;
        if lock.try_lock().is_err() {
            return Err(io::Error::other("另一個 Wisp 視窗正在更新"));
        }
        let name = format!("WispSetup-{}.exe", manifest.version);
        let path = folder.join(&name);
        let done = async {
            let url = format!("{source}/{name}");
            let show = |percent| self.set(proxy, Status::Loading(percent));
            fetch(&client, &url, &manifest, &path, show).await?;
            self.set(proxy, Status::Installing);
            let mut setup = std::process::Command::new(&path);
            setup.arg("--silent").arg("--dir").arg(&place.root);
            tokio::task::spawn_blocking(move || setup.output())
                .await
                .map_err(io::Error::other)?
        }
        .await;
        let _ = std::fs::remove_file(&path);
        let out = done?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            return Err(io::Error::other(format!("無法安裝：{}", text.trim())));
        }
        Ok(Status::Ready(manifest.version))
    }

    pub fn ask_rules(&self, runtime: &Runtime, proxy: EventLoopProxy<Event>) {
        let this = self.clone();
        runtime.spawn(async move { this.renew(&proxy).await });
    }
    /// Fetch the ad rules. What is there stays if that fails.
    async fn renew(&self, proxy: &EventLoopProxy<Event>) {
        if self.rules.swap(true, Ordering::AcqRel) {
            return;
        }
        let load = async {
            let text = small(&client(false)?, RULES, 16 << 20).await?;
            crate::engine::net_interceptor::save_rules(&text)
        };
        let result = load.await.map_err(|e| e.to_string());
        self.rules.store(false, Ordering::Release);
        let _ = proxy.send_event(Event::Rules(result));
    }
}

#[test]
fn only_signed_versions() {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let own = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let other = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let key = hex(own.public_key().as_ref());
    let text = format!(
        r#"{{"version":"0.2.0","size":5,"sha256":"{}"}}"#,
        "0".repeat(64)
    );
    let text = text.as_bytes();
    let good = hex(own.sign(text).as_ref());
    assert_eq!(
        verify(&key, text, good.as_bytes()).unwrap().version,
        "0.2.0"
    );
    let changed = String::from_utf8_lossy(text).replace("0.2.0", "0.3.0");
    assert!(verify(&key, changed.as_bytes(), good.as_bytes()).is_none());
    let bad = hex(other.sign(text).as_ref());
    for bad in [bad.as_str(), "", "zz", "é", &good[2..]] {
        assert!(verify(&key, text, bad.as_bytes()).is_none(), "{bad}");
    }
    // The key in the browser is one.
    assert_eq!(bytes(KEY).unwrap().len(), 32);
    // A signed name cannot lead to another folder.
    let odd = br#"{"version":"../../x","size":5,"sha256":""}"#;
    assert!(verify(&key, odd, hex(own.sign(odd).as_ref()).as_bytes()).is_none());
}
