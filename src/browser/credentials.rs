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

#[derive(PartialEq, Eq)]
pub struct Site(String);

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
    fn target(&self) -> Vec<u16> {
        format!("Wisp:v1:{}", self.0)
            .encode_utf16()
            .chain([0])
            .collect()
    }
    pub fn save(&self, user: &str, password: &str) -> io::Result<()> {
        if user.trim().is_empty()
            || user.contains('\0')
            || password.is_empty()
            || password.contains('\0')
            || user.encode_utf16().count() > CRED_MAX_USERNAME_LENGTH as usize
            || password.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut target = self.target();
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
    pub fn delete(&self) -> io::Result<()> {
        let target = self.target();
        // SAFETY: target is a live NUL-terminated UTF-16 buffer for this call.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub fn read<T>(
        &self,
        consume: impl FnOnce(&[u16], &[u8]) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        let target = self.target();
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
    pub fn username(&self) -> io::Result<Option<String>> {
        self.read(|user, _| String::from_utf16(user).map_err(|_| io::ErrorKind::InvalidData.into()))
    }
    pub fn holds(&self, name: &str, password: &str) -> bool {
        let same = self.read(|user, blob| {
            Ok(user.iter().copied().eq(name.encode_utf16()) && blob == password.as_bytes())
        });
        matches!(same, Ok(Some(true)))
    }
    pub fn copy(&self, window: &Window, expected: &str) -> io::Result<CopyLease> {
        self.read(|user, blob| {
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
