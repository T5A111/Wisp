// Wisp persists only the regular profile's unexpired, persistent cookies.
use crate::cookie_storage::CookieStorage;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

const FILE: &str = "cookies.v1.dpapi";

#[allow(unsafe_code)]
fn transform(input: &mut [u8], protect: bool) -> io::Result<Vec<u8>> {
    let source = CRYPT_INTEGER_BLOB {
        cbData: input
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        pbData: input.as_mut_ptr(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: source borrows a live, exclusively held slice for this synchronous
    // call. out is writable, all optional parameters are null. DPAPI owns the
    // returned allocation until we copy its bytes and release it once with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &source,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if out.pbData.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}

fn prune(jar: &mut CookieStorage) {
    jar.clear_session_cookies();
    jar.remove_all_expired_cookies();
}

pub(super) fn load(dir: &Path) -> CookieStorage {
    let read = || -> io::Result<CookieStorage> {
        let mut blob = fs::read(dir.join(FILE))?;
        let mut jar = serde_json::from_slice(&transform(&mut blob, false)?)?;
        prune(&mut jar);
        Ok(jar)
    };
    read().unwrap_or_else(|e| {
        if e.kind() != io::ErrorKind::NotFound {
            log::warn!("Cannot restore Wisp cookies: {:?}", e.kind());
        }
        CookieStorage::new(150)
    })
}

pub(super) fn save(dir: &Path, jar: &CookieStorage) {
    let path = dir.join(FILE);
    let write = || -> io::Result<()> {
        let snapshot = jar.persistent_snapshot();
        let blob = transform(&mut serde_json::to_vec(&snapshot)?, true)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&blob)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&path).map_err(|e| e.error)?;
        Ok(())
    };
    if let Err(e) = write() {
        log::error!("Cannot persist Wisp cookies: {:?}", e.kind());
        // Never resurrect an old login after a failed deletion checkpoint.
        if let Err(err) = fs::remove_file(path)
            && err.kind() != io::ErrorKind::NotFound
        {
            log::error!("Cannot invalidate old cookie snapshot: {:?}", err.kind());
        }
    }
}
