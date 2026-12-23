use std::{
    io,
    num::NonZeroU32,
    ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site(String);

/// Listing while another thread writes can miss records, so only one works at a time.
static STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn store() -> std::sync::MutexGuard<'static, ()> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Each user has their own entries. The first one keeps the names used before.
fn prefix(user: &str) -> String {
    if user == super::users::FIRST {
        "Wisp:v1:".into()
    } else {
        format!("Wisp:user:{user}:v1:")
    }
}

/// The sites Wisp has a password for, with every account name. Passwords are not read.
pub fn saved() -> io::Result<Vec<(Site, String)>> {
    saved_by(super::users::current())
}

/// Delete everything a user saved.
pub fn forget(user: &str) -> io::Result<()> {
    if user == super::users::FIRST {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    forget_all(&[user.to_owned()])
}

/// Delete what all these users saved, before Wisp is removed.
pub fn forget_all(users: &[String]) -> io::Result<()> {
    for user in users {
        for (site, name) in saved_by(user)? {
            site.delete_for(user, &name)?;
        }
        forget_sync(user)?;
    }
    Ok(())
}

/// The password of the synchronization has a place of its own. No user has this name.
fn sync_owner(user: &str) -> String {
    if cfg!(test) {
        format!("sync:test:{}:{user}", std::process::id())
    } else {
        format!("sync:{user}")
    }
}
const SYNC: &str = "sync";
pub fn sync(user: &str) -> io::Result<Option<Zeroizing<String>>> {
    read_target(&sync_target(user), |_, blob| {
        let text = std::str::from_utf8(blob).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Zeroizing::new(text.to_owned()))
    })
}
pub fn keep_sync(user: &str, secret: &str) -> io::Result<()> {
    write_target(sync_target(user), SYNC, secret)
}
pub fn forget_sync(user: &str) -> io::Result<()> {
    absent(delete_target(&sync_target(user)))
}
fn sync_target(user: &str) -> Vec<u16> {
    wide(&format!("{}{SYNC}", prefix(&sync_owner(user))))
}
fn absent(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                || e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// Save or replace a password that came from another device.
pub fn put(user: &str, origin: &str, name: &str, password: &str) -> io::Result<()> {
    let url = url::Url::parse(origin).map_err(|_| io::ErrorKind::InvalidInput)?;
    let site = Site::from_url(&url).ok_or(io::ErrorKind::InvalidInput)?;
    site.save_for(user, name, password)
}
/// True only if Windows says that there is no such password. A list is no proof.
pub fn gone(user: &str, origin: &str, name: &str) -> bool {
    let base = format!("{}{origin}", prefix(user));
    let own = format!("{base}#{}", encoded(name));
    [base, own].iter().all(|target| {
        let same = |found: &[u16], _: &[u8]| Ok(found.iter().copied().eq(name.encode_utf16()));
        matches!(read_target(&wide(target), same), Ok(None | Some(false)))
    })
}
fn encoded(name: &str) -> String {
    percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string()
}
pub fn take(user: &str, origin: &str, name: &str) -> io::Result<()> {
    absent(Site(origin.into()).delete_for(user, name))
}

/// Site, account name and password of everything the current user saved.
pub fn export() -> io::Result<Vec<(String, String, String)>> {
    export_of(super::users::current())
}
pub fn export_of(owner: &str) -> io::Result<Vec<(String, String, String)>> {
    let mut all = vec![];
    for (site, name) in saved_by(owner)? {
        let entry = site.read_for(owner, &name, |user, blob| {
            let text = |_| io::Error::from(io::ErrorKind::InvalidData);
            Ok((
                String::from_utf16(user).map_err(|_| io::ErrorKind::InvalidData)?,
                std::str::from_utf8(blob).map_err(text)?.to_owned(),
            ))
        })?;
        if let Some((name, password)) = entry {
            all.push((site.0, name, password));
        }
    }
    Ok(all)
}

/// Save passwords for accounts that have none yet. Returns how many could not be saved.
pub fn import(user: &str, entries: &[(String, String, String)]) -> usize {
    entries
        .iter()
        .filter(|(origin, name, password)| {
            let site = url::Url::parse(origin).ok();
            let Some(site) = site.as_ref().and_then(Site::from_url) else {
                return true;
            };
            match site.accounts_of(user) {
                Ok(known) if known.contains(name) => false,
                Ok(_) => site.save_for(user, name, password).is_err(),
                Err(_) => true,
            }
        })
        .count()
}

fn saved_by(user: &str) -> io::Result<Vec<(Site, String)>> {
    // Tests must not depend on, or show, what the user of this computer saved.
    if cfg!(test) && user == super::users::FIRST {
        return Ok(vec![]);
    }
    let mut sites: Vec<_> = records(&prefix(user))?
        .into_iter()
        .map(|(rest, name)| {
            // An origin has no fragment, so this only divides what Wisp added.
            let site = rest.split_once('#').map_or(rest.as_str(), |(site, _)| site);
            (Site(site.into()), name)
        })
        .collect();
    sites.sort();
    Ok(sites)
}

/// Every record whose name begins with `prefix`: the rest of its name, and the account.
fn records(prefix: &str) -> io::Result<Vec<(String, String)>> {
    let filter: Vec<u16> = format!("{prefix}*").encode_utf16().chain([0]).collect();
    let (mut count, mut list) = (0, ptr::null_mut());
    let _alone = store();
    // SAFETY: filter is a live NUL-terminated buffer and both results are writable.
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) } == 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(vec![])
        } else {
            Err(e)
        };
    }
    let text = |raw: *const u16| {
        if raw.is_null() {
            return None;
        }
        // SAFETY: Windows terminates both names, which are at most 32767 long.
        let units = unsafe {
            let len = (0..32768).position(|n| *raw.add(n) == 0)?;
            std::slice::from_raw_parts(raw, len)
        };
        String::from_utf16(units).ok()
    };
    // SAFETY: on success the list holds `count` live records in one allocation.
    let list_of = unsafe { std::slice::from_raw_parts(list, count as usize) };
    let found = list_of
        .iter()
        .filter_map(|record| {
            // SAFETY: every entry points into the same allocation.
            let record = unsafe { record.as_ref()? };
            let site = text(record.TargetName)?.strip_prefix(prefix)?.to_owned();
            // Passwords came along unasked. Do not leave copies in freed memory.
            if !record.CredentialBlob.is_null() {
                // SAFETY: the blob is a writable part of the allocation Wisp owns.
                unsafe {
                    std::slice::from_raw_parts_mut(
                        record.CredentialBlob,
                        record.CredentialBlobSize as usize,
                    )
                }
                .zeroize();
            }
            Some((site, text(record.UserName).unwrap_or_default()))
        })
        .collect();
    // SAFETY: the list came from CredEnumerateW and is not used afterwards.
    unsafe { CredFree(list.cast()) };
    Ok(found)
}

fn write_target(mut target: Vec<u16>, user: &str, password: &str) -> io::Result<()> {
    let _alone = store();
    let mut name: Vec<_> = user.encode_utf16().chain([0]).collect();
    let mut secret = Zeroizing::new(password.as_bytes().to_vec());
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: name.as_mut_ptr(),
        CredentialBlobSize: secret.len() as u32,
        CredentialBlob: secret.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: both UTF-16 buffers are NUL terminated and all three buffers
    // live through this synchronous call. The blob length is in bytes.
    if unsafe { CredWriteW(&record, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn delete_target(target: &[u16]) -> io::Result<()> {
    let _alone = store();
    // SAFETY: target is a live NUL-terminated UTF-16 buffer for this call.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn read_target<T>(
    target: &[u16],
    consume: impl FnOnce(&[u16], &[u8]) -> io::Result<T>,
) -> io::Result<Option<T>> {
    let _alone = store();
    let mut raw = ptr::null_mut();
    // SAFETY: target remains valid, raw is a writable out parameter.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    struct Record(*mut CREDENTIALW);
    impl Drop for Record {
        fn drop(&mut self) {
            // SAFETY: unique allocation returned by CredReadW, freed once
            // after the borrowed fields are no longer used.
            unsafe { CredFree(self.0.cast()) }
        }
    }
    let owned = Record(raw);
    // SAFETY: on success Windows supplies one live record with a terminated
    // username and a sized blob. No borrow escapes the callback.
    unsafe {
        let record = owned.0.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        if record.UserName.is_null()
            || record.CredentialBlob.is_null()
            || record.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut n = 0;
        while n <= CRED_MAX_USERNAME_LENGTH as usize && *record.UserName.add(n) != 0 {
            n += 1;
        }
        if n > CRED_MAX_USERNAME_LENGTH as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let user = std::slice::from_raw_parts(record.UserName, n);
        let blob = std::slice::from_raw_parts_mut(
            record.CredentialBlob,
            record.CredentialBlobSize as usize,
        );
        let result = consume(user, blob);
        blob.zeroize();
        result.map(Some)
    }
}

impl Site {
    pub fn from_url(url: &url::Url) -> Option<Self> {
        (url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none())
        .then(|| Self(url.origin().ascii_serialization()))
    }
    pub fn label(&self) -> &str {
        &self.0
    }
    /// The account names saved for this site.
    pub fn accounts(&self) -> io::Result<Vec<String>> {
        self.accounts_of(super::users::current())
    }
    fn accounts_of(&self, owner: &str) -> io::Result<Vec<String>> {
        let own = self.records_of(owner)?;
        Ok(own.into_iter().map(|(_, name)| name).collect())
    }
    /// The full names of the records, and their accounts.
    fn records_of(&self, owner: &str) -> io::Result<Vec<(String, String)>> {
        let base = format!("{}{}", prefix(owner), self.0);
        let mut own = records(&base)?;
        // Another port can begin with the same digits.
        own.retain(|(rest, _)| rest.is_empty() || rest.starts_with('#'));
        for (rest, _) in &mut own {
            rest.insert_str(0, &base);
        }
        own.sort();
        Ok(own)
    }
    /// The record of an account, or the one it should get. The first account of a site
    /// uses the plain name, which is all that earlier versions know.
    fn target(&self, owner: &str, name: &str) -> io::Result<(Vec<u16>, bool)> {
        let own = self.records_of(owner)?;
        let known = own.iter().find(|(_, other)| other == name);
        let target = match known {
            Some((target, _)) => target.clone(),
            None => {
                let base = format!("{}{}", prefix(owner), self.0);
                if own.iter().any(|(target, _)| *target == base) {
                    format!("{base}#{}", encoded(name))
                } else {
                    base
                }
            }
        };
        Ok((wide(&target), known.is_some()))
    }
    pub fn save(&self, user: &str, password: &str) -> io::Result<()> {
        self.save_for(super::users::current(), user, password)
    }
    fn save_for(&self, owner: &str, user: &str, password: &str) -> io::Result<()> {
        if user.trim().is_empty()
            || user.contains('\0')
            || password.is_empty()
            || password.contains('\0')
            || user.encode_utf16().count() > CRED_MAX_USERNAME_LENGTH as usize
            || password.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (target, _) = self.target(owner, user)?;
        write_target(target, user, password)
    }
    pub fn delete(&self, name: &str) -> io::Result<()> {
        self.delete_for(super::users::current(), name)
    }
    fn delete_for(&self, owner: &str, name: &str) -> io::Result<()> {
        let (target, known) = self.target(owner, name)?;
        if !known {
            return Err(io::ErrorKind::NotFound.into());
        }
        delete_target(&target)
    }
    pub fn read<T>(
        &self,
        name: &str,
        consume: impl FnOnce(&[u16], &[u8]) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        self.read_for(super::users::current(), name, consume)
    }
    fn read_for<T>(
        &self,
        owner: &str,
        name: &str,
        consume: impl FnOnce(&[u16], &[u8]) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        let (target, known) = self.target(owner, name)?;
        if !known {
            return Ok(None);
        }
        read_target(&target, consume)
    }
    pub fn holds(&self, name: &str, password: &str) -> bool {
        let same = self.read(name, |user, blob| {
            Ok(user.iter().copied().eq(name.encode_utf16()) && blob == password.as_bytes())
        });
        matches!(same, Ok(Some(true)))
    }
    pub fn copy(&self, window: &Window, expected: &str) -> io::Result<CopyLease> {
        self.read(expected, |user, blob| {
            if !user.iter().copied().eq(expected.encode_utf16()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let text = std::str::from_utf8(blob).map_err(|_| io::ErrorKind::InvalidData)?;
            if text.is_empty() || text.contains('\0') {
                return Err(io::ErrorKind::InvalidData.into());
            }
            CopyLease::new(window, text)
        })?
        .ok_or(io::ErrorKind::NotFound.into())
    }
}

pub struct CopyLease {
    sequence: NonZeroU32,
    due: Instant,
}
impl CopyLease {
    fn new(window: &Window, text: &str) -> io::Result<Self> {
        let RawWindowHandle::Win32(handle) = window
            .window_handle()
            .map_err(|_| io::ErrorKind::Other)?
            .as_raw()
        else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let marker = clipboard_win::register_format("ExcludeClipboardContentFromMonitorProcessing")
            .ok_or(io::ErrorKind::Other)?;
        let bytes = Zeroizing::new(
            text.encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let _guard = clipboard_win::Clipboard::new_for(handle.hwnd.get() as _)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        clipboard_win::raw::set(marker.get(), &[1]).map_err(|_| io::ErrorKind::Other)?;
        clipboard_win::raw::set_without_clear(clipboard_win::formats::CF_UNICODETEXT, &bytes)
            .map_err(|_| io::ErrorKind::Other)?;
        let Some(sequence) = clipboard_win::seq_num() else {
            let _ = clipboard_win::empty();
            return Err(io::ErrorKind::Other.into());
        };
        Ok(Self {
            sequence,
            due: Instant::now() + Duration::from_secs(30),
        })
    }
    fn clear(&self) -> bool {
        let Ok(_guard) = clipboard_win::Clipboard::new() else {
            return false;
        };
        match clipboard_win::seq_num() {
            Some(seq) if seq == self.sequence => clipboard_win::empty().is_ok(),
            Some(_) => true,
            None => false,
        }
    }
    pub fn poll(lease: &mut Option<Self>) -> Option<Instant> {
        let item = lease.as_mut()?;
        if Instant::now() >= item.due {
            if item.clear() {
                *lease = None;
                return None;
            }
            item.due = Instant::now() + Duration::from_secs(1);
        }
        Some(item.due)
    }
}
impl Drop for CopyLease {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

#[test]
fn scope_is_the_exact_secure_origin() {
    let site = |url: &str| Site::from_url(&url::Url::parse(url).unwrap());
    let base = site("https://example.org/login");
    assert!(base.is_some() && base == site("https://EXAMPLE.org:443/?q=x"));
    for other in [
        "https://sub.example.org/",
        "https://example.org:444/",
        "https://example.org.evil.test/",
    ] {
        assert!(base != site(other));
    }
    for invalid in [
        "http://example.org/",
        "https://user@example.org/",
        "data:,test",
    ] {
        assert!(site(invalid).is_none());
    }
}

#[test]
fn users_do_not_share_passwords() {
    // Users that Wisp cannot create, so nothing real is touched.
    let users = ["testa", "testb"].map(|name| format!("{name}{}", std::process::id()));
    struct Cleanup([String; 2]);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for user in &self.0 {
                let _ = forget(user);
            }
        }
    }
    let users = Cleanup(users);
    let [a, b] = &users.0;
    let site = Site("https://wisp-users.invalid".into());
    let entry = |name: &str, password: &str| (site.0.clone(), name.to_owned(), password.to_owned());
    let bad = ("http://plain.invalid".into(), "x".into(), "y".into());
    assert_eq!(import(a, &[entry("me", "one"), bad]), 1);
    assert_eq!(import(b, &[entry("you", "two")]), 0);
    // What is there stays.
    assert_eq!(import(a, &[entry("me", "three")]), 0);
    let secret = |user: &str, name: &str| {
        let entry = site.read_for(user, name, |_, blob| Ok(blob.to_vec()));
        entry.unwrap()
    };
    let read = |user: &str| secret(user, "me").or_else(|| secret(user, "you"));
    assert_eq!(
        (read(a), read(b)),
        (Some(b"one".to_vec()), Some(b"two".to_vec()))
    );
    assert!(site.read("me", |_, _| Ok(())).unwrap().is_none());
    assert_eq!(saved_by(a).unwrap().len(), 1);

    // Several accounts on one site. Another port is another site.
    let near = Site(format!("{}:8", site.0));
    let nearer = Site(format!("{}:80", site.0));
    near.save_for(a, "port", "8").unwrap();
    nearer.save_for(a, "port", "80").unwrap();
    assert_eq!(
        import(a, &[entry("二 #/%", "four"), entry("ME", "five")]),
        0
    );
    assert_eq!(site.accounts_of(a).unwrap().len(), 3);
    assert_eq!(near.accounts_of(a).unwrap(), ["port"]);
    site.save_for(a, "二 #/%", "six").unwrap();
    assert_eq!(secret(a, "二 #/%"), Some(b"six".to_vec()));
    assert_eq!(secret(a, "ME"), Some(b"five".to_vec()));
    // Removing the first account leaves the others alone.
    site.delete_for(a, "me").unwrap();
    assert!(site.delete_for(a, "me").is_err() && secret(a, "me").is_none());
    assert_eq!(secret(a, "ME"), Some(b"five".to_vec()));
    site.save_for(a, "me", "one").unwrap();
    assert_eq!(saved_by(a).unwrap().len(), 5);
    forget(a).unwrap();
    assert!(read(a).is_none() && read(b).is_some());
    assert!(saved_by(a).unwrap().is_empty());
    site.save_for(a, "me", "one").unwrap();
    forget_all(&users.0).unwrap();
    assert!(read(a).is_none() && read(b).is_none());
    assert!(forget(super::users::FIRST).is_err());
}
