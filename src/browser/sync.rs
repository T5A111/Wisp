//! Several computers share settings through a folder that OneDrive, Google Drive, Dropbox
//! or a similar program keeps in step. Wisp has no server for this.
//!
//! Every device writes one encrypted file of its own, so two devices never write the same
//! file. It holds everything the device knows, deletions included. Of each entry the
//! newest version wins. A table remembers what was in step last time: whatever differs
//! from it was changed here since.
use super::{backup, credentials, storage::Storage, users};
use crate::ui::layout::Layout;
use aws_lc_rs::aead::{Aad, LessSafeKey, NONCE_LEN, Nonce};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"WISPSYN1";
const SALT: usize = 16;
const HEAD: usize = 8 + SALT + NONCE_LEN;
const VERSION: u32 = 1;
const EXTENSION: &str = "wispsync";
const FOLDER: &str = "Wisp 同步";
const LIMIT: u64 = 64 << 20;
const TICK: Duration = Duration::from_secs(60);
/// Visits alone are not worth an upload every minute.
const VISITS_WAIT: Duration = Duration::from_secs(600);
const VISITS: usize = 3000;
const VISITS_AGE: i64 = 90 * 86400;
/// Deletions are remembered for this long, in milliseconds.
const GRAVE: i64 = 400 * 86_400_000;

// The first letter of a key tells what the entry is.
const ALWAYS: &str = "pbsag";
const HISTORY: &str = "hc";
const PASSWORDS: &str = "w";

type State = BTreeMap<String, (Option<String>, i64)>;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// Nothing means that it was deleted.
    value: Option<String>,
    /// Milliseconds since 1970.
    time: i64,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
struct Content {
    version: u32,
    device: String,
    written: i64,
    entries: Vec<(String, Entry)>,
}

struct Plan {
    /// What has to change here.
    apply: Vec<(String, Entry)>,
    state: State,
    publish: Vec<(String, Entry)>,
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as i64)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || text.len() % 2 != 0 {
        return None;
    }
    let pair = |i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok();
    (0..text.len()).step_by(2).map(pair).collect()
}
fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0; N];
    aws_lc_rs::rand::fill(&mut out).map_err(|_| "無法產生金鑰")?;
    Ok(out)
}

fn web(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| super::storage::persistable_session_url(&url))
}

/// The end of the second in which a page was visited.
fn visited(value: &str) -> Option<i64> {
    let (_, at): (String, i64) = serde_json::from_str(value).ok()?;
    at.checked_mul(1000)?.checked_add(999)
}
fn cleared<'a>(value: impl IntoIterator<Item = Option<&'a String>>) -> i64 {
    let times = value.into_iter().flatten().filter_map(|v| v.parse().ok());
    let last: i64 = times.max().unwrap_or(0);
    last.saturating_mul(1000).saturating_add(999)
}

/// Compare what is here with what was here last time and with the other devices.
/// `kept` knows visits that still exist but are too old to be sent.
fn merge(
    kinds: &str,
    local: &[(String, String)],
    old: &State,
    remote: &HashMap<String, (usize, Entry)>,
    now: i64,
    sign: &dyn Fn(&str, &str) -> String,
    kept: &dyn Fn(&str) -> bool,
) -> Plan {
    let kind = |key: &str| key.chars().next().filter(|c| kinds.contains(*c));
    let known: HashSet<_> = old.keys().filter_map(|key| kind(key)).collect();
    // Everything before the last clearing of the history is gone on every device.
    let clearing = cleared([
        local.iter().find(|(key, _)| key == "c:").map(|(_, v)| v),
        remote.get("c:").and_then(|(_, e)| e.value.as_ref()),
    ]);
    let gone = |key: &str, time: i64| {
        key.starts_with("h:") && time <= clearing || time < now.saturating_sub(GRAVE)
    };
    let here: HashMap<&str, &str> = local.iter().map(|(k, v)| (&**k, &**v)).collect();
    let mut plan = Plan {
        apply: vec![],
        state: State::new(),
        publish: vec![],
    };
    let mut mine: Vec<(&str, Entry)> = vec![];
    for (key, value) in local {
        let Some(kind) = kind(key) else { continue };
        let visit = (kind == 'h').then(|| visited(value)).flatten();
        let there = remote.get(key).map(|(_, e)| e);
        let time = match old.get(key) {
            Some((Some(hash), time)) if *hash == sign(key, value) => *time,
            Some((None, time)) => visit.unwrap_or(now).max(time.saturating_add(1)),
            Some((_, time)) => visit.unwrap_or_else(|| now.max(time.saturating_add(1))),
            None => match (visit, there) {
                (Some(visit), _) => visit,
                // A device that joins takes over what the others agreed on.
                (_, Some(e)) if !known.contains(&kind) && e.value.is_some() => 0,
                // But joining loses nothing that was here.
                (_, Some(e)) if !known.contains(&kind) => now.max(e.time.saturating_add(1)),
                _ => now,
            },
        };
        if kind == 'h' && time <= clearing {
            continue;
        }
        mine.push((
            key,
            Entry {
                value: Some(value.clone()),
                time,
            },
        ));
    }
    for (key, (hash, time)) in old {
        if kind(key).is_none() {
            // Not taking part at the moment.
        } else if here.contains_key(&**key) || gone(key, *time) && hash.is_none() {
        } else if key.starts_with("h:") && *time <= clearing {
        } else if hash.is_some() && kept(key) {
            if remote.get(key).is_none_or(|(_, e)| e.time <= *time) {
                plan.state.insert(key.clone(), (hash.clone(), *time));
            }
        } else {
            let time = match hash {
                Some(_) => now.max(time.saturating_add(1)),
                None => *time,
            };
            mine.push((key, Entry { value: None, time }));
        }
    }
    let mut seen = HashSet::new();
    for (key, entry) in mine {
        seen.insert(key);
        let better = remote
            .get(key)
            .filter(|(_, e)| (e.time, &e.value) > (entry.time, &entry.value));
        let winner = better.map_or(&entry, |(_, e)| e).clone();
        if winner.value != entry.value {
            plan.apply.push((key.into(), winner.clone()));
        }
        let hash = winner.value.as_ref().map(|v| sign(key, v));
        plan.state.insert(key.into(), (hash, winner.time));
        plan.publish.push((key.into(), winner));
    }
    let mut fresh: Vec<_> = remote
        .iter()
        .filter(|(key, (_, e))| {
            kind(key).is_some()
                && !seen.contains(&***key)
                && !plan.state.contains_key(*key)
                && !(gone(key, e.time) && (e.value.is_none() || key.starts_with("h:")))
        })
        .collect();
    // Bookmarks keep the order they have on the other device.
    fresh.sort_by_key(|(key, (order, _))| (*order, *key));
    for (key, (_, entry)) in fresh {
        // Older visits can be here without having been sent.
        if entry.value.is_some() || key.starts_with("h:") {
            plan.apply.push((key.clone(), entry.clone()));
        }
        let hash = entry.value.as_ref().map(|v| sign(key, v));
        plan.state.insert(key.clone(), (hash, entry.time));
        plan.publish.push((key.clone(), entry.clone()));
    }
    plan
}

/// Keys are expensive to make, on purpose. Each device keeps its salt.
#[derive(Default)]
struct Keys(HashMap<[u8; SALT], LessSafeKey>);
impl Keys {
    fn get(&mut self, password: &str, salt: [u8; SALT]) -> Result<&LessSafeKey, String> {
        use std::collections::hash_map::Entry::*;
        match self.0.entry(salt) {
            Occupied(found) => Ok(found.into_mut()),
            Vacant(empty) => {
                let key = backup::key(password, &salt, backup::COST).ok_or("無法產生金鑰")?;
                Ok(empty.insert(key))
            }
        }
    }
}

fn seal(key: &LessSafeKey, salt: [u8; SALT], content: &Content) -> Result<Vec<u8>, String> {
    const FAILED: &str = "無法加密同步檔";
    let nonce: [u8; NONCE_LEN] = random()?;
    let mut file = [&MAGIC[..], &salt, &nonce].concat();
    let mut body = Zeroizing::new(serde_json::to_vec(content).map_err(|_| FAILED)?);
    let nonce = Nonce::assume_unique_for_key(nonce);
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(&file[..]), &mut body)
        .map_err(|_| FAILED)?;
    file.extend_from_slice(&body);
    file.extend_from_slice(tag.as_ref());
    Ok(file)
}

fn unseal(keys: &mut Keys, password: &str, file: &[u8]) -> Result<Content, String> {
    const DAMAGED: &str = "同步檔不完整或已損壞";
    if file.len() <= HEAD || !file.starts_with(MAGIC) {
        return Err(DAMAGED.into());
    }
    let (head, body) = file.split_at(HEAD);
    let salt = head[8..8 + SALT].try_into().map_err(|_| DAMAGED)?;
    let nonce = Nonce::try_assume_unique_for_key(&head[8 + SALT..]).map_err(|_| DAMAGED)?;
    let mut body = Zeroizing::new(body.to_vec());
    let plain = keys
        .get(password, salt)?
        .open_in_place(nonce, Aad::from(head), &mut body)
        .map_err(|_| "同步密碼不正確，或同步檔已損壞")?;
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let version: Version = serde_json::from_slice(plain).map_err(|_| DAMAGED)?;
    if version.version > VERSION {
        return Err("另一台裝置使用較新版本的 Wisp，請先更新".into());
    }
    serde_json::from_slice(plain).map_err(|_| DAMAGED.into())
}

/// The name, path and state of every file that devices left in the folder.
fn files(folder: &Path) -> std::io::Result<Vec<(String, PathBuf, String)>> {
    let mut list = vec![];
    for entry in folder.read_dir()?.flatten() {
        let path = entry.path();
        let about = match entry.metadata() {
            Ok(about) if about.is_file() && about.len() <= LIMIT => about,
            _ => continue,
        };
        if path.extension().is_some_and(|e| e == EXTENSION)
            && let Ok(name) = entry.file_name().into_string()
        {
            let at = about
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            let stamp = format!("{}:{}", about.len(), at.unwrap_or_default().as_nanos());
            list.push((name, path, stamp));
        }
    }
    list.sort();
    Ok(list)
}

/// Where the files go when the user chose this folder.
pub fn place(chosen: &Path) -> PathBuf {
    let own = chosen.file_name().is_some_and(|name| name == FOLDER);
    if own || files(chosen).is_ok_and(|list| !list.is_empty()) {
        chosen.to_owned()
    } else {
        chosen.join(FOLDER)
    }
}
/// The name of the file that this device writes.
pub fn own_file(db: &Storage) -> String {
    let id = db.text_option("sync_device").unwrap_or_default();
    format!("{id}.{EXTENSION}")
}
/// Another device already writes to this folder.
pub fn in_use(folder: &Path, own: &str) -> bool {
    files(folder).is_ok_and(|list| list.iter().any(|(name, ..)| *name != own))
}
/// The dialog begins where a cloud folder probably is.
pub fn likely() -> Option<PathBuf> {
    let one = std::env::var_os("OneDrive").map(PathBuf::from);
    let home = dirs::home_dir();
    let others = ["Dropbox", "Google Drive", "我的雲端硬碟"];
    let others = home
        .into_iter()
        .flat_map(|h| others.map(|name| h.join(name)));
    one.into_iter().chain(others).find(|path| path.is_dir())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Nothing while synchronization is off.
    pub folder: Option<PathBuf>,
    /// Seconds since 1970 of the last success.
    pub last: Option<i64>,
    pub error: Option<String>,
    /// Name of the other devices, and when they last wrote.
    pub devices: Vec<(String, i64)>,
    pub history: bool,
    pub passwords: bool,
}

#[derive(Debug)]
pub enum Report {
    /// A folder was chosen. True if other devices use it already.
    Folder(PathBuf, bool),
    Cancelled,
    /// The answer to something the user asked for.
    Asked(Status, Result<(), String>),
    /// Data changed here, perhaps with another appearance.
    Changed(Status, Option<String>),
    Status(Status),
}

pub enum Command {
    Join {
        folder: PathBuf,
        password: Zeroizing<String>,
        history: bool,
        passwords: bool,
    },
    Include {
        history: bool,
        passwords: bool,
    },
    Now,
    Leave,
    Quit(Sender<()>),
}

/// The synchronization of this window. Its thread exists only when it is needed.
pub struct Sync {
    send: Option<Sender<Command>>,
    report: std::sync::Arc<dyn Fn(Report) + Send + std::marker::Sync>,
}
impl Sync {
    pub fn new(
        db: &Storage,
        report: impl Fn(Report) + Send + std::marker::Sync + 'static,
    ) -> (Self, Status) {
        let mut sync = Self {
            send: None,
            report: std::sync::Arc::new(report),
        };
        let status = status(db);
        if status.folder.is_some() && !super::private::on() {
            sync.start();
        }
        (sync, status)
    }
    fn start(&mut self) {
        let (send, receive) = channel();
        let report = self.report.clone();
        let started = std::thread::Builder::new()
            .name("Sync".into())
            .spawn(move || {
                let folder = users::folder(users::current()).ok_or("找不到使用者的資料夾".into());
                match folder.and_then(|folder| Worker::new(&folder, users::current())) {
                    Ok(worker) => worker.run(&receive, &*report),
                    Err(e) => report(Report::Asked(Status::default(), Err(e))),
                }
            });
        if started.is_ok() {
            self.send = Some(send);
        }
    }
    pub fn tell(&mut self, command: Command) {
        if self.send.is_none() {
            self.start();
        }
        if let Some(send) = &self.send
            && send.send(command).is_err()
        {
            self.send = None;
            let text = "同步已停止，請再試一次".to_owned();
            (self.report)(Report::Asked(Status::default(), Err(text)));
        }
    }
    /// Hand over the last changes before Wisp ends. A slow drive must not hold it up.
    pub fn finish(&mut self) {
        if let Some(send) = self.send.take() {
            let (done, wait) = channel();
            if send.send(Command::Quit(done)).is_ok() {
                let _ = wait.recv_timeout(Duration::from_secs(3));
            }
        }
    }
}

fn status(db: &Storage) -> Status {
    let folder = db.text_option("sync_folder").filter(|f| !f.is_empty());
    let devices = || {
        let mut query = db
            .connection()
            .prepare("SELECT device,max(written) FROM sync_seen GROUP BY device ORDER BY 1")?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    Status {
        last: db.option("sync_last").map(|t| t as i64),
        error: None,
        devices: folder
            .as_ref()
            .and_then(|_| devices().ok())
            .unwrap_or_default(),
        history: db.option("sync_history") == Some(1),
        passwords: db.option("sync_passwords") == Some(1),
        folder: folder.map(Into::into),
    }
}

struct Secret {
    password: Zeroizing<String>,
    /// Signs what the table remembers, so that it tells nothing about passwords.
    sign: aws_lc_rs::hmac::Key,
}

struct Worker {
    db: Storage,
    home: PathBuf,
    user: String,
    keys: Keys,
    secret: Option<Secret>,
    /// The database had this version after the last step.
    version: i64,
    turns: u32,
    /// Visits wait to be written.
    owed: bool,
    written: Option<Instant>,
}

fn broken(e: rusqlite::Error) -> String {
    format!("無法讀寫資料：{e}")
}

impl Worker {
    fn new(home: &Path, user: &str) -> Result<Self, String> {
        let db = Storage::at(home).map_err(broken)?;
        let raw = db.connection();
        raw.busy_timeout(Duration::from_secs(5)).map_err(broken)?;
        raw.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_state(key TEXT PRIMARY KEY,hash TEXT,time INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS sync_seen(name TEXT PRIMARY KEY,stamp TEXT NOT NULL,device TEXT NOT NULL,written INTEGER NOT NULL);",
        )
        .map_err(broken)?;
        Ok(Self {
            db,
            home: home.into(),
            user: user.into(),
            keys: Keys::default(),
            secret: None,
            version: -1,
            turns: 0,
            owed: false,
            written: None,
        })
    }

    fn run(mut self, receive: &Receiver<Command>, report: &dyn Fn(Report)) {
        // Starting Wisp comes first.
        let mut wait = Duration::from_secs(5);
        loop {
            let on = status(&self.db).folder.is_some();
            let command = if on {
                receive.recv_timeout(wait)
            } else {
                receive.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            wait = TICK;
            let asked = match command {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => None,
                Ok(Command::Quit(done)) => {
                    if on && let Err(e) = self.step(true, &mut None) {
                        eprintln!("Sync: {e}");
                    }
                    let _ = done.send(());
                    return;
                }
                Ok(Command::Now) => Some(Ok(())),
                Ok(Command::Join {
                    folder,
                    password,
                    history,
                    passwords,
                }) => Some(self.join(&folder, password, history, passwords)),
                Ok(Command::Include { history, passwords }) => {
                    Some(self.include(history, passwords).map_err(broken))
                }
                Ok(Command::Leave) => {
                    let left = self.leave();
                    report(Report::Asked(status(&self.db), left));
                    continue;
                }
            };
            let mut look = None;
            let forced = asked.is_some();
            let before = status(&self.db);
            let done = match asked {
                Some(Err(e)) => Err(e),
                _ => self.step(forced, &mut look),
            };
            let mut after = status(&self.db);
            if let Ok(true) = done {
                report(Report::Changed(after.clone(), look));
            }
            let done = done.map(drop);
            if forced {
                report(Report::Asked(after, done));
            } else {
                after.error = done.err();
                if after != before || after.error.is_some() {
                    report(Report::Status(after));
                }
            }
        }
    }

    /// Start with this folder. What the other devices have wins over the settings here,
    /// and everything else is added on both sides.
    fn join(
        &mut self,
        folder: &Path,
        password: Zeroizing<String>,
        history: bool,
        passwords: bool,
    ) -> Result<(), String> {
        if password.chars().count() < backup::SHORTEST {
            return Err("同步密碼至少需要 8 個字元".into());
        }
        let unreadable = |e| format!("無法使用這個資料夾：{e}");
        std::fs::create_dir_all(folder).map_err(unreadable)?;
        let list = files(folder).map_err(unreadable)?;
        let mut keys = Keys::default();
        let mut problem = None;
        // An old file of this device is going to be replaced.
        let own = own_file(&self.db);
        let others: Vec<_> = list.iter().filter(|(name, ..)| *name != own).collect();
        let mut fits = others.is_empty();
        for (_, path, _) in others {
            let content = std::fs::read(path).map_err(unreadable)?;
            match unseal(&mut keys, &password, &content) {
                Ok(_) => {
                    fits = true;
                    break;
                }
                Err(e) => problem = Some(e),
            }
        }
        if !fits {
            return Err(problem.unwrap_or_default());
        }
        let sign: [u8; 32] = random()?;
        let secret = Zeroizing::new(format!("{}{}", hex(&sign), &*password));
        credentials::keep_sync(&self.user, &secret)
            .map_err(|e| format!("無法儲存同步密碼：{e}"))?;
        self.keys = keys;
        self.secret = None;
        self.forget().map_err(broken)?;
        for key in ["sync_device", "sync_salt"] {
            if self.db.text_option(key).is_none_or(|id| id.is_empty()) {
                self.db.set_text_option(key, &hex(&random::<SALT>()?));
            }
        }
        self.db.set_option("sync_history", history.into());
        self.db.set_option("sync_passwords", passwords.into());
        let folder = folder.to_str().ok_or("不支援這個資料夾的名稱")?;
        self.db.set_text_option("sync_folder", folder);
        Ok(())
    }

    fn forget(&self) -> rusqlite::Result<()> {
        self.db.connection().execute_batch(
            "DELETE FROM sync_state; DELETE FROM sync_seen;
             DELETE FROM preferences WHERE key IN ('sync_last','sync_sent','sync_sent_all','history_cleared');",
        )
    }

    /// Choose what takes part. Something that joins later starts afresh.
    fn include(&mut self, history: bool, passwords: bool) -> rusqlite::Result<()> {
        let db = self.db.connection();
        if history != (self.db.option("sync_history") == Some(1)) {
            db.execute_batch(
                "DELETE FROM sync_state WHERE substr(key,1,2) IN ('h:','c:');
                 DELETE FROM preferences WHERE key='history_cleared';",
            )?;
        }
        if passwords != (self.db.option("sync_passwords") == Some(1)) {
            db.execute("DELETE FROM sync_state WHERE substr(key,1,2)='w:'", [])?;
        }
        // Read all files again.
        db.execute("UPDATE sync_seen SET stamp=''", [])?;
        self.db.set_option("sync_history", history.into());
        self.db.set_option("sync_passwords", passwords.into());
        Ok(())
    }

    /// The files stay, because the other devices may still need them.
    fn leave(&mut self) -> Result<(), String> {
        self.db.set_text_option("sync_folder", "");
        self.secret = None;
        self.keys = Keys::default();
        self.forget().map_err(broken)?;
        credentials::forget_sync(&self.user).map_err(|e| format!("無法刪除同步密碼：{e}"))
    }

    fn unlock(&mut self) -> Result<(), String> {
        if self.secret.is_some() {
            return Ok(());
        }
        let secret = credentials::sync(&self.user).map_err(|e| format!("無法讀取同步密碼：{e}"))?;
        let Some((sign, password)) = secret.as_ref().and_then(|s| s.split_at_checked(64)) else {
            // The data was copied from another computer, which still uses this name.
            self.db.set_text_option("sync_device", "");
            return Err("找不到同步密碼，請停止同步後重新設定".into());
        };
        let sign = Zeroizing::new(unhex(sign).ok_or("同步密碼已損壞，請重新設定")?);
        self.secret = Some(Secret {
            password: Zeroizing::new(password.into()),
            sign: aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, &sign),
        });
        Ok(())
    }

    /// Exchange changes with the folder. True if something changed here.
    fn step(&mut self, force: bool, look: &mut Option<String>) -> Result<bool, String> {
        let status = status(&self.db);
        let folder = status.folder.ok_or("同步沒有開啟")?;
        self.unlock()?;
        let list =
            files(&folder).map_err(|_| "找不到同步資料夾，請確認雲端硬碟程式已啟動".to_owned())?;
        let own = own_file(&self.db);
        let missing = !list.iter().any(|(name, ..)| *name == own);
        let seen = self.seen().map_err(broken)?;
        let new: Vec<_> = list
            .iter()
            .filter(|(name, _, stamp)| *name != own && seen.get(name) != Some(stamp))
            .collect();
        let version = self.data_version().map_err(broken)?;
        self.turns += 1;
        // Saved passwords are not in the database, so look at everything now and then.
        let idle = version == self.version && !self.owed && self.turns % 10 != 0;
        if new.is_empty() && idle && !missing && !force {
            return Ok(false);
        }

        let secret = self.secret.as_ref().ok_or("找不到同步密碼")?;
        let mut remote: HashMap<String, (usize, Entry)> = HashMap::new();
        let mut read = vec![];
        let mut problem = None;
        for (name, path, stamp) in new {
            let content = std::fs::read(path).map_err(|e| format!("無法讀取同步檔：{e}"));
            match content.and_then(|file| unseal(&mut self.keys, &secret.password, &file)) {
                Ok(mut content) => {
                    for (order, (key, entry)) in content.entries.drain(..).enumerate() {
                        let Some(entry) = acceptable(&key, entry) else {
                            continue;
                        };
                        match remote.get(&key) {
                            Some((_, e)) if (e.time, &e.value) >= (entry.time, &entry.value) => {}
                            _ => drop(remote.insert(key, (order, entry))),
                        }
                    }
                    read.push((name, stamp, content.device.clone(), content.written));
                }
                // The others can still be used. This one is tried again.
                Err(e) => problem = Some(e),
            }
        }

        let sign = |key: &str, value: &str| {
            let mut context = aws_lc_rs::hmac::Context::with_key(&secret.sign);
            context.update(key.as_bytes());
            context.update(&[0]);
            context.update(value.as_bytes());
            hex(&context.sign().as_ref()[..16])
        };
        let kinds = if status.history {
            format!("{ALWAYS}{HISTORY}")
        } else {
            ALWAYS.into()
        };
        let time = now();
        let raw = self.db.connection();
        let tx =
            rusqlite::Transaction::new_unchecked(raw, rusqlite::TransactionBehavior::Immediate)
                .map_err(broken)?;
        let old = state(raw, &kinds).map_err(broken)?;
        let first = !old.contains_key("c:") && !old.keys().any(|k| k.starts_with("h:"));
        let local = self.local(status.history).map_err(broken)?;
        let lost = lost_visits(raw).map_err(broken)?;
        let mut plan = merge(&kinds, &local, &old, &remote, time, &sign, &|key| {
            key.starts_with("h:") && !lost.contains(key)
        });
        let mut changed = !plan.apply.is_empty();
        for (key, entry) in &plan.apply {
            if key == "a:" {
                self.wear(entry.value.as_deref().unwrap_or_default())
                    .map_err(|e| format!("無法寫入外觀設定：{e}"))?;
                look.clone_from(&entry.value);
            } else {
                apply(raw, key, entry, first).map_err(broken)?;
            }
        }
        remember(raw, &old, &plan.state).map_err(broken)?;
        tx.commit().map_err(broken)?;

        if status.passwords {
            let old = state(raw, PASSWORDS).map_err(broken)?;
            let local = credentials::export_of(&self.user)
                .map_err(|e| format!("無法讀取已儲存的密碼：{e}"))?;
            let local: Vec<_> = local
                .into_iter()
                .map(|(site, name, password)| (format!("w:{site}\n{name}"), password))
                .collect();
            // A wrong deletion would reach every device, so make sure.
            let here: HashSet<&str> = local.iter().map(|(key, _)| &**key).collect();
            for (key, (hash, _)) in &old {
                let (site, name) = key[2..].split_once('\n').unwrap_or_default();
                if hash.is_some()
                    && !here.contains(&**key)
                    && !credentials::gone(&self.user, site, name)
                {
                    return Err("暫時無法讀取所有密碼，稍後會再試".into());
                }
            }
            drop(here);
            let mut more = merge(PASSWORDS, &local, &old, &remote, time, &sign, &|_| false);
            for (_, mut password) in local {
                password.zeroize();
            }
            for (key, entry) in &more.apply {
                let (site, name) = key[2..].split_once('\n').unwrap_or_default();
                let done = match &entry.value {
                    Some(password) => credentials::put(&self.user, site, name, password),
                    None => credentials::take(&self.user, site, name),
                };
                if done.is_ok() {
                    changed = true;
                    continue;
                }
                problem = Some("有密碼無法儲存到這台電腦".into());
                // Otherwise the next step would take this for a deletion by the user.
                match old.get(key) {
                    Some(before) => drop(more.state.insert(key.clone(), before.clone())),
                    None => drop(more.state.remove(key)),
                }
            }
            remember(raw, &old, &more.state).map_err(broken)?;
            plan.publish.append(&mut more.publish);
        }

        self.publish(&folder.join(own), plan.publish, missing, force)?;
        let raw = self.db.connection();
        for (name, stamp, device, written) in read {
            raw.execute(
                "INSERT OR REPLACE INTO sync_seen VALUES(?,?,?,?)",
                params![name, stamp, device, written],
            )
            .map_err(broken)?;
        }
        for name in seen.keys() {
            if !list.iter().any(|(there, ..)| there == name) {
                raw.execute("DELETE FROM sync_seen WHERE name=?", [name])
                    .map_err(broken)?;
            }
        }
        self.version = version;
        match problem {
            // What did arrive has to be shown all the same.
            Some(e) if !changed => Err(e),
            Some(e) => {
                eprintln!("Sync: {e}");
                Ok(true)
            }
            None => {
                self.db.set_option("sync_last", (time / 1000) as u64);
                Ok(changed)
            }
        }
    }

    fn publish(
        &mut self,
        path: &Path,
        mut entries: Vec<(String, Entry)>,
        missing: bool,
        force: bool,
    ) -> Result<(), String> {
        // Independent of the order, which differs between devices.
        let sum = |visits: bool| {
            let mut sorted: Vec<_> = entries
                .iter()
                .filter(|(key, _)| visits || !key.starts_with("h:"))
                .collect();
            sorted.sort_by_key(|(key, _)| key);
            let mut context = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
            for (key, entry) in sorted {
                context.update(key.as_bytes());
                context.update(&[0, entry.value.is_some().into()]);
                context.update(&entry.time.to_le_bytes());
            }
            hex(context.finish().as_ref())
        };
        let (most, all) = (sum(false), sum(true));
        let same = |key, sum: &String| self.db.text_option(key).as_ref() == Some(sum);
        if !missing && same("sync_sent_all", &all) {
            self.owed = false;
            return Ok(());
        }
        let recent = self.written.is_some_and(|at| at.elapsed() < VISITS_WAIT);
        if !missing && !force && recent && same("sync_sent", &most) {
            self.owed = true;
            return Ok(());
        }
        let secret = self.secret.as_ref().ok_or("找不到同步密碼")?;
        let salt = self.db.text_option("sync_salt").and_then(|s| unhex(&s));
        let salt = salt
            .and_then(|s| s.try_into().ok())
            .ok_or("同步設定已損壞")?;
        let content = Content {
            version: VERSION,
            device: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Wisp".into()),
            written: now() / 1000,
            entries: std::mem::take(&mut entries),
        };
        let file = seal(self.keys.get(&secret.password, salt)?, salt, &content)?;
        backup::write(path, &file).map_err(|e| format!("無法寫入同步資料夾：{e}"))?;
        self.db.set_text_option("sync_sent", &most);
        self.db.set_text_option("sync_sent_all", &all);
        self.written = Some(Instant::now());
        self.owed = false;
        Ok(())
    }

    /// The window may already be closing, so the file is written here.
    fn wear(&self, look: &str) -> std::io::Result<()> {
        let path = self.home.join(Layout::FILE);
        let old = std::fs::read_to_string(&path)
            .map_or_else(|_| Layout::default(), |raw| Layout::parse(&raw));
        let new = Layout {
            width: old.width,
            ..Layout::parse(look)
        };
        std::fs::write(path, new.text())
    }
    fn seen(&self) -> rusqlite::Result<HashMap<String, String>> {
        let mut query = self
            .db
            .connection()
            .prepare("SELECT name,stamp FROM sync_seen")?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }
    /// Changes when another connection wrote something.
    fn data_version(&self) -> rusqlite::Result<i64> {
        self.db
            .connection()
            .query_row("PRAGMA data_version", [], |r| r.get(0))
    }

    /// Everything here except passwords, by key.
    fn local(&self, history: bool) -> rusqlite::Result<Vec<(String, String)>> {
        let data = self.db.export(false)?;
        let mut list = vec![];
        for (key, value) in &data.preferences {
            list.push((format!("p:{key}"), value.clone()));
        }
        let folders: HashMap<_, _> = data.folders.iter().map(|(u, f)| (u, f)).collect();
        for (url, title) in data.bookmarks.iter().filter(|(url, _)| web(url)) {
            let folder = folders.get(url).map_or("", |f| f.as_str());
            list.push((format!("b:{url}"), text(&(title, folder))));
        }
        let sites: Vec<_> = data.shortcuts.iter().map(|(u, n, _)| (u, n)).collect();
        list.push(("s:".into(), text(&sites)));
        for (origin, feature, allow) in data.permissions.iter().filter(|(url, ..)| web(url)) {
            let value = if *allow { "1" } else { "0" };
            list.push((format!("g:{origin}\n{feature}"), value.into()));
        }
        if let Ok(look) = std::fs::read_to_string(self.home.join(Layout::FILE)) {
            list.push(("a:".into(), plain_look(&look)));
        }
        if history {
            if let Some(at) = self.db.text_option("history_cleared") {
                list.push(("c:".into(), at));
            }
            let mut query = self.db.connection().prepare(
                "SELECT url,title,visited FROM history WHERE visited>unixepoch()-?
                 ORDER BY visited DESC,rowid DESC LIMIT ?",
            )?;
            let mut rows = query.query(params![VISITS_AGE, VISITS as i64])?;
            while let Some(row) = rows.next()? {
                let (url, title): (String, String) = (row.get(0)?, row.get(1)?);
                if web(&url) {
                    let value = text(&(title, row.get::<_, i64>(2)?));
                    list.push((format!("h:{url}"), value));
                }
            }
        }
        Ok(list)
    }
}

/// Text and numbers always have a JSON form.
fn text(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The width of the sidebar depends on the screen, so it does not travel.
fn plain_look(raw: &str) -> String {
    Layout {
        width: Layout::default().width,
        ..Layout::parse(raw)
    }
    .text()
}

/// What another device sent, unless this version cannot use it.
fn acceptable(key: &str, mut entry: Entry) -> Option<Entry> {
    let rest = key.get(2..).filter(|_| key.as_bytes()[1] == b':')?;
    let value = entry.value.as_deref();
    let fine = match key.as_bytes()[0] {
        b'p' => Storage::shared(rest),
        b'b' => {
            web(rest) && value.is_none_or(|v| serde_json::from_str::<(String, String)>(v).is_ok())
        }
        b's' => {
            let list = serde_json::from_str::<Vec<(String, String)>>(value?).ok()?;
            rest.is_empty() && list.len() <= 7 && list.iter().all(|(url, _)| web(url))
        }
        b'g' => rest.split_once('\n').is_some_and(|(origin, _)| web(origin)),
        b'h' => web(rest) && value.is_none_or(|v| visited(v).is_some()),
        b'c' => rest.is_empty() && value?.parse::<i64>().is_ok(),
        b'w' => rest.contains('\n'),
        b'a' => {
            let look = plain_look(value?);
            entry.value = Some(look);
            rest.is_empty()
        }
        _ => false,
    };
    fine.then_some(entry)
}

fn state(db: &Connection, kinds: &str) -> rusqlite::Result<State> {
    let mut query =
        db.prepare("SELECT key,hash,time FROM sync_state WHERE instr(?,substr(key,1,1))>0")?;
    query
        .query_map([kinds], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect()
}
fn remember(db: &Connection, old: &State, new: &State) -> rusqlite::Result<()> {
    let tx = if db.is_autocommit() {
        Some(db.unchecked_transaction()?)
    } else {
        None
    };
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        db.prepare_cached("DELETE FROM sync_state WHERE key=?")?
            .execute([key])?;
    }
    for (key, (hash, time)) in new.iter().filter(|(key, now)| old.get(*key) != Some(now)) {
        db.prepare_cached("INSERT OR REPLACE INTO sync_state VALUES(?,?,?)")?
            .execute(params![key, hash, time])?;
    }
    tx.map_or(Ok(()), |tx| tx.commit())
}

/// Visits that were in step and that the user has deleted since.
fn lost_visits(db: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut query = db.prepare(
        "SELECT key FROM sync_state WHERE substr(key,1,2)='h:' AND hash IS NOT NULL
         AND NOT EXISTS(SELECT 1 FROM history WHERE url=substr(key,3))",
    )?;
    query.query_map([], |r| r.get(0))?.collect()
}

fn apply(db: &Connection, key: &str, entry: &Entry, first: bool) -> rusqlite::Result<()> {
    let rest = &key[2..];
    let value = entry.value.as_deref();
    match (key.as_bytes()[0], value) {
        (b'p', Some(value)) => {
            db.execute(
                "INSERT OR REPLACE INTO preferences VALUES(?,?)",
                [rest, value],
            )?;
        }
        (b'p', None) => {
            db.execute("DELETE FROM preferences WHERE key=?", [rest])?;
        }
        (b'b', Some(value)) => {
            let (title, folder): (String, String) = serde_json::from_str(value).unwrap_or_default();
            db.execute(
                "INSERT INTO bookmarks(url,title,folder) VALUES(?,?,?)
                 ON CONFLICT(url) DO UPDATE SET title=excluded.title,folder=excluded.folder",
                [rest, &title, &folder],
            )?;
        }
        (b'b', None) => {
            db.execute("DELETE FROM bookmarks WHERE url=?", [rest])?;
        }
        (b's', Some(value)) => {
            let sites: Vec<(String, String)> = serde_json::from_str(value).unwrap_or_default();
            let mut icons = vec![];
            for (url, _) in &sites {
                let icon: Option<Option<Vec<u8>>> = db
                    .query_row("SELECT rgba FROM shortcuts WHERE url=?", [url], |r| {
                        r.get(0)
                    })
                    .optional()?;
                icons.push(icon.flatten());
            }
            db.execute("DELETE FROM shortcuts", [])?;
            for ((url, name), icon) in sites.iter().zip(icons) {
                db.execute(
                    "INSERT OR IGNORE INTO shortcuts VALUES(?,?,?)",
                    params![url, name, icon],
                )?;
            }
        }
        (b'g', value) => {
            let (origin, feature) = rest.split_once('\n').unwrap_or_default();
            match value {
                Some(value) => db.execute(
                    "INSERT OR REPLACE INTO permissions VALUES(?,?,?)",
                    params![origin, feature, value == "1"],
                )?,
                None => db.execute(
                    "DELETE FROM permissions WHERE origin=? AND feature=?",
                    [origin, feature],
                )?,
            };
        }
        (b'h', Some(value)) => {
            let (title, at): (String, i64) = serde_json::from_str(value).unwrap_or_default();
            db.execute(
                "INSERT INTO history VALUES(?,?,min(?,unixepoch())) ON CONFLICT(url)
                 DO UPDATE SET title=excluded.title,visited=excluded.visited WHERE excluded.visited>=visited",
                params![rest, title, at],
            )?;
        }
        (b'h', None) => {
            db.execute(
                "DELETE FROM history WHERE url=? AND visited<=?",
                params![rest, entry.time / 1000],
            )?;
        }
        (b'c', Some(value)) => {
            db.execute(
                "INSERT OR REPLACE INTO preferences VALUES('history_cleared',?)",
                [value],
            )?;
            // Someone who just joined did not ask for this.
            if !first {
                db.execute(
                    "DELETE FROM history WHERE visited<=CAST(? AS INTEGER)",
                    [value],
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Device {
        worker: Worker,
        _home: tempfile::TempDir,
    }
    impl Device {
        fn new(user: &str) -> Self {
            let home = tempfile::tempdir().unwrap();
            let worker = Worker::new(home.path(), user).unwrap();
            Self {
                worker,
                _home: home,
            }
        }
        fn join(&mut self, folder: &Path, password: &str, history: bool) -> Result<bool, String> {
            let password = Zeroizing::new(password.to_owned());
            self.worker.join(folder, password, history, false)?;
            self.worker.step(true, &mut None)
        }
        fn step(&mut self) -> bool {
            // Entries are ordered by the millisecond.
            std::thread::sleep(Duration::from_millis(3));
            self.worker.step(true, &mut None).unwrap()
        }
        fn db(&self) -> &Storage {
            &self.worker.db
        }
        fn marks(&self) -> Vec<(String, String)> {
            let list = self.db().bookmarks().unwrap();
            list.into_iter().map(|b| (b.title, b.folder)).collect()
        }
        fn visits(&self) -> Vec<String> {
            let list = self.db().history("", 100).unwrap();
            list.into_iter().map(|v| v.title).collect()
        }
        fn past(&self, url: &str, seconds: i64) {
            self.db()
                .connection()
                .execute(
                    "INSERT OR REPLACE INTO history VALUES(?1,?1,unixepoch()-?2)",
                    params![url, seconds],
                )
                .unwrap();
        }
    }
    impl Drop for Device {
        fn drop(&mut self) {
            let _ = self.worker.leave();
        }
    }
    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    #[test]
    fn devices_agree_and_lose_nothing() {
        let cloud = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (Device::new("a1"), Device::new("b1"));
        let [one, two, three] =
            ["https://1.test/", "https://2.test/", "https://3.test/"].map(|u| url(u));
        a.db().bookmark(&one, "One", false).unwrap();
        a.db().bookmark(&two, "Two", false).unwrap();
        a.db().set_option("engine", 2);
        std::fs::write(
            a.worker.home.join(Layout::FILE),
            "true 300 Rail Light true false",
        )
        .unwrap();
        b.db().bookmark(&two, "Zwei", false).unwrap();
        b.db().bookmark(&three, "Three", false).unwrap();
        b.db().set_option("engine", 1);
        b.db().set_text_option("download_folder", "D:/here");
        std::fs::write(
            b.worker.home.join(Layout::FILE),
            "false 200 Open Dark true true",
        )
        .unwrap();

        assert!(!a.join(cloud.path(), "correct horse", false).unwrap());
        assert!(b.join(cloud.path(), "wrong password", false).is_err());
        assert!(status(b.db()).folder.is_none());
        assert_eq!(files(cloud.path()).unwrap().len(), 1);
        assert!(b.join(cloud.path(), "correct horse", false).unwrap());
        // The settings of the first device, the bookmarks of both.
        assert_eq!(b.db().option("engine"), Some(2));
        assert_eq!(b.marks().len(), 3);
        assert!(b.marks().contains(&("Two".into(), String::new())));
        let look = std::fs::read_to_string(b.worker.home.join(Layout::FILE)).unwrap();
        assert_eq!(look, "true 200 Rail Light true false");
        assert!(a.step());
        assert_eq!(a.marks().len(), 3);
        assert_eq!(a.db().text_option("download_folder"), None);
        // Now both are quiet, and no file changes any more.
        b.step();
        let before = files(cloud.path()).unwrap();
        assert!(!a.step() && !b.step());
        assert_eq!(files(cloud.path()).unwrap(), before);
        assert_eq!(status(a.db()).devices.len(), 1);

        // A deletion and changes on both sides while apart.
        a.db().bookmark(&one, "", true).unwrap();
        a.db().rename_folder("", "Work").unwrap();
        b.db().set_option("engine", 0);
        std::thread::sleep(Duration::from_millis(3));
        a.step();
        b.step();
        a.step();
        for device in [&a, &b] {
            let marks = device.marks();
            assert_eq!(marks.len(), 2, "{marks:?}");
            assert!(marks.iter().all(|(_, folder)| folder == "Work"));
            assert_eq!(device.db().option("engine"), Some(0));
        }
        // A third device does not bring back what was deleted, but keeps its own.
        let mut c = Device::new("c1");
        c.join(cloud.path(), "correct horse", false).unwrap();
        assert_eq!(c.marks().len(), 2);
        // Added again after the deletion.
        b.db().bookmark(&one, "Again", false).unwrap();
        b.step();
        assert!(a.step() && a.marks().len() == 3);
        // Nothing readable in the folder.
        for (_, path, _) in files(cloud.path()).unwrap() {
            let content = std::fs::read(path).unwrap();
            assert!(!content.windows(6).any(|w| w == b"3.test"));
        }
        // A lost drive changes nothing.
        let gone = cloud.path().to_owned();
        cloud.close().unwrap();
        assert!(a.worker.step(true, &mut None).is_err());
        assert!(!gone.exists() && a.marks().len() == 3);
    }

    #[test]
    fn a_cleared_history_stays_cleared() {
        let cloud = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (Device::new("a2"), Device::new("b2"));
        a.past("https://a.test/", 500);
        b.past("https://b.test/", 400);
        a.join(cloud.path(), "correct horse", true).unwrap();
        b.join(cloud.path(), "correct horse", true).unwrap();
        a.step();
        assert_eq!((a.visits().len(), b.visits().len()), (2, 2));
        // One address.
        a.db().forget_visits(&[url("https://b.test/")]).unwrap();
        a.step();
        b.step();
        assert_eq!(b.visits(), ["https://a.test/"]);
        // Everything, while the other one still adds an older visit.
        a.db().clear_history().unwrap();
        a.step();
        b.past("https://late.test/", 60);
        b.step();
        a.step();
        assert!(a.visits().is_empty() && b.visits().is_empty());
        // A new device keeps its own old visits to itself.
        let mut c = Device::new("c2");
        c.past("https://c.test/", 300);
        c.join(cloud.path(), "correct horse", true).unwrap();
        a.step();
        assert_eq!((c.visits().len(), a.visits().len()), (1, 0));
    }

    #[test]
    fn passwords_follow_only_when_wanted() {
        let cloud = tempfile::tempdir().unwrap();
        let id = |n: u32| format!("{:x}", u64::from(std::process::id()) * 16 + u64::from(n));
        let users = [id(1), id(2)];
        let site = "https://sync.invalid";
        let (mut a, mut b) = (Device::new(&users[0]), Device::new(&users[1]));
        credentials::put(&users[0], site, "me", "first").unwrap();
        a.join(cloud.path(), "correct horse", false).unwrap();
        b.join(cloud.path(), "correct horse", false).unwrap();
        a.worker.include(false, true).unwrap();
        a.step();
        b.step();
        assert!(credentials::export_of(&users[1]).unwrap().is_empty());
        b.worker.include(false, true).unwrap();
        b.step();
        let of = |user: &str| credentials::export_of(user).unwrap();
        assert_eq!(of(&users[1])[0].2, "first");
        credentials::put(&users[1], site, "me", "second").unwrap();
        b.step();
        a.step();
        assert_eq!(of(&users[0])[0].2, "second");
        credentials::take(&users[0], site, "me").unwrap();
        a.step();
        b.step();
        assert!(of(&users[1]).is_empty());
        // Data that was copied to another computer comes without the credentials.
        credentials::put(&users[0], site, "me", "third").unwrap();
        a.step();
        b.step();
        credentials::forget(&users[0]).unwrap();
        a.worker.secret = None;
        assert!(a.worker.step(true, &mut None).is_err());
        b.step();
        assert_eq!(of(&users[1])[0].2, "third");
        credentials::forget(&users[1]).unwrap();
    }
}
