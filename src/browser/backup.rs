//! A backup is one file. Its content is encrypted with a key made from a password that
//! only the user knows (Argon2id, AES-256-GCM).
use super::storage::Storage;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"WISPBAK1";
const SALT: usize = 16;
/// Magic, three numbers for the key, salt, nonce.
const HEAD: usize = 8 + 12 + SALT + NONCE_LEN;
/// 64 MiB of memory, three passes, one lane.
pub(super) const COST: [u32; 3] = [65536, 3, 1];
const VERSION: u32 = 1;
pub const LIMIT: u64 = 256 << 20;
pub const EXTENSION: &str = "wispbackup";
pub const SHORTEST: usize = 8;

#[derive(Default, Serialize, Deserialize)]
pub struct Data {
    pub version: u32,
    pub name: String,
    pub color: usize,
    pub appearance: String,
    pub preferences: Vec<(String, String)>,
    /// Address and title, oldest first.
    pub bookmarks: Vec<(String, String)>,
    /// Address and folder, for bookmarks that are in one.
    #[serde(default)]
    pub folders: Vec<(String, String)>,
    pub shortcuts: Vec<(String, String, Option<Vec<u8>>)>,
    pub history: Vec<(String, String, i64)>,
    pub permissions: Vec<(String, String, bool)>,
    /// Site, account name, password.
    pub passwords: Vec<(String, String, String)>,
}

impl Drop for Data {
    fn drop(&mut self) {
        for (_, _, password) in &mut self.passwords {
            password.zeroize();
        }
    }
}
impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Data")
    }
}

/// How a background step of a backup ended.
#[derive(Debug)]
pub enum Outcome {
    Saved(String),
    /// A backup was chosen: its name and content.
    Chosen(String, std::sync::Arc<Vec<u8>>),
    /// A backup was decrypted, for a new user or for the current one.
    Read(Box<Data>, bool),
    Cancelled,
    Failed(String),
}

pub(super) fn key(password: &str, salt: &[u8], cost: [u32; 3]) -> Option<LessSafeKey> {
    let params = argon2::Params::new(cost[0], cost[1], cost[2], Some(32)).ok()?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(password.as_bytes(), salt, &mut *key)
        .ok()?;
    UnboundKey::new(&AES_256_GCM, &*key)
        .ok()
        .map(LessSafeKey::new)
}

pub fn seal(data: &Data, password: &str) -> Result<Vec<u8>, &'static str> {
    const FAILED: &str = "無法加密備份";
    if password.chars().count() < SHORTEST {
        return Err("備份密碼至少需要 8 個字元");
    }
    let mut file = Vec::with_capacity(HEAD);
    file.extend_from_slice(MAGIC);
    for n in COST {
        file.extend_from_slice(&n.to_le_bytes());
    }
    let mut random = [0u8; SALT + NONCE_LEN];
    aws_lc_rs::rand::fill(&mut random).map_err(|_| FAILED)?;
    file.extend_from_slice(&random);
    let mut body = Zeroizing::new(serde_json::to_vec(data).map_err(|_| FAILED)?);
    let nonce = Nonce::try_assume_unique_for_key(&random[SALT..]).map_err(|_| FAILED)?;
    let tag = key(password, &random[..SALT], COST)
        .ok_or(FAILED)?
        .seal_in_place_separate_tag(nonce, Aad::from(&file[..HEAD]), &mut body)
        .map_err(|_| FAILED)?;
    file.extend_from_slice(&body);
    file.extend_from_slice(tag.as_ref());
    Ok(file)
}

pub fn recognized(file: &[u8]) -> bool {
    file.len() > HEAD && file.starts_with(MAGIC)
}

pub fn open(file: &[u8], password: &str) -> Result<Data, &'static str> {
    if !recognized(file) {
        return Err("這不是 Wisp 的備份檔");
    }
    let (head, body) = file.split_at(HEAD);
    let number = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let cost = [number(8), number(12), number(16)];
    // A forged file must not take all memory or run for hours.
    if cost[0] > 1 << 20 || cost[1] > 16 || cost[2] > 16 {
        return Err("這個備份檔已損壞");
    }
    let salt = &head[20..20 + SALT];
    let nonce =
        Nonce::try_assume_unique_for_key(&head[20 + SALT..]).map_err(|_| "這個備份檔已損壞")?;
    let mut body = Zeroizing::new(body.to_vec());
    let plain = key(password, salt, cost)
        .ok_or("這個備份檔已損壞")?
        .open_in_place(nonce, Aad::from(head), &mut body)
        .map_err(|_| "密碼不正確，或備份檔已損壞")?;
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    match serde_json::from_slice::<Version>(plain) {
        Ok(v) if v.version > VERSION => return Err("這個備份來自較新版本的 Wisp，請先更新"),
        _ => {}
    }
    serde_json::from_slice(plain).map_err(|_| "這個備份檔已損壞")
}

/// Everything of the current user except site data and logins, which sites tie to
/// the browser they were made for.
pub fn collect(
    db: &Storage,
    appearance: String,
    history: bool,
    passwords: bool,
) -> Result<Data, String> {
    let user = super::users::list()
        .into_iter()
        .find(|u| u.id == super::users::current());
    let mut data = db
        .export(history)
        .map_err(|e| format!("無法讀取資料：{e}"))?;
    data.version = VERSION;
    if let Some(user) = user {
        data.name = user.name;
        data.color = user.color;
    }
    data.appearance = appearance;
    #[cfg(windows)]
    if passwords {
        data.passwords =
            super::credentials::export().map_err(|e| format!("無法讀取已儲存的密碼：{e}"))?;
    }
    #[cfg(not(windows))]
    let _ = passwords;
    Ok(data)
}

/// Write a file completely, or leave what was there.
pub fn write(path: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let folder = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Put a backup into the data of a user. Returns how many passwords could not be saved.
pub fn restore(data: &Data, db: &Storage, user: &str, fresh: bool) -> Result<usize, String> {
    db.import(data, fresh)
        .map_err(|e| format!("無法寫入資料：{e}"))?;
    #[cfg(windows)]
    let failed = super::credentials::import(user, &data.passwords);
    #[cfg(not(windows))]
    let failed = {
        let _ = user;
        data.passwords.len()
    };
    Ok(failed)
}

#[test]
fn backups_open_only_with_their_password() {
    let mut data = Data::default();
    data.name = "我".into();
    data.bookmarks = vec![("https://a.test/".into(), "測試".into())];
    data.passwords = vec![("https://a.test".into(), "me".into(), "秘密 secret-7".into())];
    assert!(seal(&data, "short").is_err());
    let file = seal(&data, "correct horse").unwrap();
    let again = seal(&data, "correct horse").unwrap();
    // Nothing readable, and no two files are alike.
    for secret in ["secret-7", "a.test", "correct"] {
        assert!(!file.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    assert_ne!(file[HEAD..], again[HEAD..]);
    let read = open(&file, "correct horse").unwrap();
    assert_eq!(
        (read.name.as_str(), &read.passwords),
        ("我", &data.passwords)
    );
    assert_eq!(read.bookmarks, data.bookmarks);
    assert!(open(&file, "correct horsE").is_err());
    // Every part is protected, the header included.
    for at in [0, 12, 21, 40, HEAD, file.len() - 1] {
        let mut bad = file.clone();
        bad[at] ^= 1;
        assert!(open(&bad, "correct horse").is_err(), "{at}");
    }
    assert!(open(&file[..file.len() - 1], "correct horse").is_err());
    assert!(open(&file[..20], "correct horse").is_err());
    let mut newer = Data::default();
    newer.version = VERSION + 1;
    let newer = seal(&newer, "correct horse").unwrap();
    assert!(open(&newer, "correct horse").unwrap_err().contains("較新"));
}
