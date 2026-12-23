//! What the installer, the starter and the packing tool have in common.
//!
//! ```text
//! Wisp\Wisp.exe               starts the current version, also after an update
//! Wisp\state.txt              current, previous and broken version
//! Wisp\versions\0.1.0\        one complete version
//! Wisp\versions\0.1.0\ok      it has run without a problem
//! ```
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

pub mod place;

/// The kind of resource that holds the files of the installer.
pub const RT_RCDATA: windows::core::PCWSTR = windows::core::PCWSTR(10 as _);
pub const STARTER: &str = "Wisp.exe";
pub const PROGRAM: &str = "wisp.exe";
pub const VERSIONS: &str = "versions";
const STATE: &str = "state.txt";
const OK: &str = "ok";
/// More than any real version, so that a broken file cannot fill the drive.
const LIMIT: u64 = 2 << 30;

pub fn number(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let mut next = || {
        let part = parts.next()?;
        let plain = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        plain.then(|| part.parse().ok())?
    };
    let number = [next()?, next()?, next()?];
    parts.next().is_none().then_some(number)
}

/// The files of a version, one after the other in one compressed stream.
pub fn pack(files: &[(String, PathBuf)], out: impl Write, level: i32) -> io::Result<()> {
    let mut out = zstd::Encoder::new(out, level)?;
    out.long_distance_matching(true)?;
    out.window_log(26)?;
    out.include_checksum(true)?;
    for (name, path) in files {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        out.write_all(&(name.len() as u32).to_le_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&size.to_le_bytes())?;
        if io::copy(&mut file, &mut out)? != size {
            return Err(io::Error::other(format!("{name} changed")));
        }
    }
    // An empty name ends the list, so that a shortened file is noticed.
    out.write_all(&[0; 4])?;
    out.finish()?.flush()
}

/// Write the files below an empty folder. `progress` gets the number of bytes written.
pub fn unpack(data: &[u8], to: &Path, mut progress: impl FnMut(u64)) -> io::Result<()> {
    let broken = || io::Error::new(io::ErrorKind::InvalidData, "安裝檔已損壞，請重新下載");
    let mut input = zstd::Decoder::new(data)?;
    input.window_log_max(27)?;
    let mut done = 0;
    loop {
        let mut length = [0; 4];
        input.read_exact(&mut length).map_err(|_| broken())?;
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 {
            // Reading on verifies the checksum of the whole stream.
            let rest = input.read(&mut [0]).map_err(|_| broken())?;
            return if rest == 0 { Ok(()) } else { Err(broken()) };
        }
        if length > 400 {
            return Err(broken());
        }
        let mut name = vec![0; length];
        input.read_exact(&mut name).map_err(|_| broken())?;
        let name = String::from_utf8(name).map_err(|_| broken())?;
        let name = Path::new(&name);
        let inside = name.components().all(|c| matches!(c, Component::Normal(_)));
        let mut size = [0; 8];
        input.read_exact(&mut size).map_err(|_| broken())?;
        let mut left = u64::from_le_bytes(size);
        if !inside || left > LIMIT || done + left > LIMIT {
            return Err(broken());
        }
        let path = to.join(name);
        fs::create_dir_all(path.parent().ok_or_else(broken)?)?;
        let mut file = BufWriter::new(File::create_new(path)?);
        let mut buffer = vec![0; 1 << 18];
        while left > 0 {
            let part = buffer.len().min(left as usize);
            input
                .read_exact(&mut buffer[..part])
                .map_err(|_| broken())?;
            file.write_all(&buffer[..part])?;
            left -= part as u64;
            done += part as u64;
            progress(done);
        }
        file.into_inner()?.sync_data()?;
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub current: String,
    pub previous: String,
    /// This version did not start. It is not installed again by itself.
    pub broken: String,
}

impl State {
    pub fn read(root: &Path) -> Self {
        let mut state = Self::default();
        for line in fs::read_to_string(root.join(STATE))
            .unwrap_or_default()
            .lines()
        {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            // Names of folders. Nothing else may get into a path.
            if number(value).is_none() {
                continue;
            }
            match key {
                "current" => state.current = value.into(),
                "previous" => state.previous = value.into(),
                "broken" => state.broken = value.into(),
                _ => {}
            }
        }
        state
    }
    pub fn write(&self, root: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        write!(
            file,
            "current={}\nprevious={}\nbroken={}\n",
            self.current, self.previous, self.broken
        )?;
        file.as_file().sync_all()?;
        file.persist(root.join(STATE))?;
        Ok(())
    }
}

pub fn version(root: &Path, version: &str) -> PathBuf {
    root.join(VERSIONS).join(version)
}
pub fn complete(root: &Path, name: &str) -> bool {
    number(name).is_some() && version(root, name).join(PROGRAM).is_file()
}
pub fn proven(root: &Path, name: &str) -> bool {
    number(name).is_some() && version(root, name).join(OK).is_file()
}

/// A program in this folder runs. Windows would still rename and partly delete it.
fn in_use(folder: &Path) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                return in_use(&path);
            }
            // Nobody can write to a program while it runs.
            path.extension().is_some_and(|kind| kind == "exe")
                && File::options().write(true).open(&path).is_err()
        })
}

/// Remove a folder of ours, unless a program in it still runs.
pub fn discard(folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    if in_use(folder) {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    // A version is removed completely or not at all, also if this is interrupted.
    let mut gone = folder.as_os_str().to_owned();
    gone.push(format!(".old{}", std::process::id()));
    let gone = PathBuf::from(gone);
    fs::rename(folder, &gone)?;
    fs::remove_dir_all(gone)
}

/// Put a version next to the others and make it the current one.
pub fn install(
    root: &Path,
    name: &str,
    payload: &[u8],
    progress: impl FnMut(u64),
) -> io::Result<()> {
    if number(name).is_none() {
        return Err(io::Error::other("版本號碼無效"));
    }
    let versions = root.join(VERSIONS);
    fs::create_dir_all(&versions)?;
    let lock = File::create(root.join("setup.lock"))?;
    if lock.try_lock().is_err() {
        return Err(io::Error::other("另一個 Wisp 安裝程式正在執行"));
    }
    let fresh = tempfile::Builder::new()
        .prefix("new-")
        .tempdir_in(&versions)?;
    let files = fresh.path().join("files");
    unpack(payload, &files, progress)?;
    if !files.join(PROGRAM).is_file() || !files.join(STARTER_IN).is_file() {
        return Err(io::Error::other("安裝檔不完整，請重新下載"));
    }
    let folder = version(root, name);
    let in_use = |_| io::Error::other("Wisp 正在執行。請關閉所有視窗後再安裝");
    discard(&folder).map_err(in_use)?;
    fs::rename(&files, &folder)?;
    starter(root, &folder)?;

    let old = State::read(root);
    let mut state = State {
        current: name.into(),
        previous: old.previous,
        broken: if old.broken == name {
            String::new()
        } else {
            old.broken
        },
    };
    // Only a version that is known to run is worth returning to.
    if old.current != name && complete(root, &old.current) && proven(root, &old.current) {
        state.previous = old.current;
    }
    if state.previous == name || !complete(root, &state.previous) {
        state.previous.clear();
    }
    state.write(root)?;
    drop(fresh);
    tidy(root, &state);
    Ok(())
}

/// The starter is part of every version, below a name that nobody starts by mistake.
pub const STARTER_IN: &str = "starter.bin";

fn starter(root: &Path, folder: &Path) -> io::Result<()> {
    let new = fs::read(folder.join(STARTER_IN))?;
    let path = root.join(STARTER);
    if fs::read(&path).is_ok_and(|old| old == new) {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(&new)?;
    file.as_file().sync_all()?;
    // A running program can be renamed, but not replaced.
    let old = root.join("Wisp.old");
    let _ = fs::remove_file(&old);
    let moved = fs::rename(&path, &old).is_ok();
    if let Err(e) = file.persist(&path) {
        if moved {
            let _ = fs::rename(&old, &path);
        }
        return Err(e.error);
    }
    let _ = fs::remove_file(old);
    Ok(())
}

/// Remove what nobody returns to. What is still in use is left for the next time.
fn tidy(root: &Path, state: &State) {
    for entry in fs::read_dir(root.join(VERSIONS))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        if name != state.current.as_str() && name != state.previous.as_str() {
            let _ = discard(&entry.path());
        }
    }
}

/// The version to start: the current one, or another one that is complete.
pub fn choose(root: &Path) -> Option<String> {
    let state = State::read(root);
    [state.current, state.previous]
        .into_iter()
        .find(|name| complete(root, name))
        .or_else(|| {
            let entries = fs::read_dir(root.join(VERSIONS)).ok()?.flatten();
            let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
            names
                .filter(|name| complete(root, name))
                .max_by_key(|name| number(name))
        })
}

/// The version did not start. Returns the one that is used from now on.
pub fn roll_back(root: &Path, failed: &str) -> Option<String> {
    let state = State::read(root);
    if state.current != failed || proven(root, failed) || !complete(root, &state.previous) {
        return None;
    }
    let state = State {
        current: state.previous,
        previous: String::new(),
        broken: failed.into(),
    };
    state.write(root).ok()?;
    Some(state.current)
}

/// Remove the program, but nothing that Wisp did not put there.
pub fn remove(root: &Path) -> io::Result<()> {
    discard(&root.join(VERSIONS))
        .map_err(|_| io::Error::other("Wisp 正在執行。請關閉所有視窗後再試"))?;
    for file in [STATE, "setup.lock", "Wisp.old", "last-check"] {
        let _ = fs::remove_file(root.join(file));
    }
    let _ = discard(&root.join("updates"));
    let starter = root.join(STARTER);
    if fs::remove_file(&starter).is_err() && starter.exists() {
        // It is this program. Windows removes old temporary files at some time.
        let name = format!("wisp-removed-{}.tmp", std::process::id());
        fs::rename(&starter, std::env::temp_dir().join(name))?;
    }
    // This fails if something else is there, which then stays.
    let _ = fs::remove_dir(root);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(program: &str) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let mut files = vec![];
        for (name, text) in [
            (PROGRAM, program),
            (STARTER_IN, "starter"),
            ("gst-plugins/a.dll", ""),
        ] {
            let path = dir.path().join(files.len().to_string());
            fs::write(&path, text).unwrap();
            files.push((name.to_owned(), path));
        }
        let mut out = vec![];
        pack(&files, &mut out, 3).unwrap();
        out
    }
    fn prove(root: &Path, name: &str) {
        fs::write(version(root, name).join(OK), "").unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn a_running_version_stays_complete() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(root, "1.0.0", &payload("one"), |_| ()).unwrap();
        let folder = version(root, "1.0.0");
        // This waits for text until it is stopped.
        let system = std::env::var("SystemRoot").unwrap();
        fs::copy(
            Path::new(&system).join(r"System32\sort.exe"),
            folder.join(PROGRAM),
        )
        .unwrap();
        let mut child = std::process::Command::new(folder.join(PROGRAM))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let removed = remove(root);
        let replaced = install(root, "1.0.0", &payload("new"), |_| ());
        // Two more versions, after which the first one is no longer needed.
        for name in ["1.0.1", "1.0.2"] {
            install(root, name, &payload("new"), |_| ()).unwrap();
            prove(root, name);
        }
        let there = folder.join("gst-plugins/a.dll").exists() && complete(root, "1.0.0");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(removed.is_err() && replaced.is_err() && there);
        install(root, "1.0.3", &payload("new"), |_| ()).unwrap();
        assert_eq!(folders(root), ["1.0.2", "1.0.3"]);
        remove(root).unwrap();
        assert!(!root.exists());
    }
    fn folders(root: &Path) -> Vec<String> {
        let entries = fs::read_dir(root.join(VERSIONS)).unwrap().flatten();
        let mut names: Vec<_> = entries
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn versions() {
        assert_eq!(number("0.10.2"), Some([0, 10, 2]));
        assert!(number("0.10.0") > number("0.9.9"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "..",
            r"1.2.3\..",
            "1.+2.3",
        ] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn installs_updates_and_returns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(root, "0.1.0", &payload("one"), |_| ()).unwrap();
        assert_eq!(choose(root).as_deref(), Some("0.1.0"));
        assert!(version(root, "0.1.0").join("gst-plugins/a.dll").is_file());
        assert_eq!(fs::read(root.join(STARTER)).unwrap(), b"starter");
        // Without another version there is nothing to return to.
        assert_eq!(roll_back(root, "0.1.0"), None);
        prove(root, "0.1.0");
        install(root, "0.2.0", &payload("two"), |_| ()).unwrap();
        assert_eq!(choose(root).as_deref(), Some("0.2.0"));
        // It never worked, so the first one comes back and is kept.
        assert_eq!(roll_back(root, "0.2.0").as_deref(), Some("0.1.0"));
        assert_eq!(State::read(root).broken, "0.2.0");
        assert_eq!(choose(root).as_deref(), Some("0.1.0"));
        install(root, "0.3.0", &payload("three"), |_| ()).unwrap();
        assert_eq!(folders(root), ["0.1.0", "0.3.0"]);
        prove(root, "0.3.0");
        assert_eq!(roll_back(root, "0.3.0"), None);
        install(root, "0.4.0", &payload("four"), |_| ()).unwrap();
        assert_eq!(folders(root), ["0.3.0", "0.4.0"]);
        // A version whose files are gone is not started.
        fs::remove_file(version(root, "0.4.0").join(PROGRAM)).unwrap();
        assert_eq!(choose(root).as_deref(), Some("0.3.0"));
        fs::remove_file(root.join(STATE)).unwrap();
        assert_eq!(choose(root).as_deref(), Some("0.3.0"));

        // Files of others survive.
        fs::write(root.join("mine.txt"), "").unwrap();
        remove(root).unwrap();
        let left: Vec<_> = fs::read_dir(root).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn damaged_files_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(root, "0.1.0", &payload("one"), |_| ()).unwrap();
        let good = payload("two");
        for cut in [0, 10, good.len() / 2, good.len() - 1] {
            assert!(install(root, "0.2.0", &good[..cut], |_| ()).is_err());
        }
        let mut bad = good.clone();
        let middle = bad.len() / 2;
        bad[middle] ^= 1;
        assert!(install(root, "0.2.0", &bad, |_| ()).is_err());
        assert_eq!(folders(root), ["0.1.0"]);
        assert_eq!(choose(root).as_deref(), Some("0.1.0"));

        // Nothing leaves the folder.
        let file = root.join("source");
        fs::write(&file, "x").unwrap();
        for name in ["../evil", "C:/evil", "/evil", "a/../../evil"] {
            let mut out = vec![];
            pack(&[(name.into(), file.clone())], &mut out, 1).unwrap();
            assert!(unpack(&out, &root.join("out"), |_| ()).is_err(), "{name}");
        }
    }

    #[test]
    fn a_running_version_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(root, "0.1.0", &payload("one"), |_| ()).unwrap();
        let used = File::open(version(root, "0.1.0").join(PROGRAM)).unwrap();
        assert!(install(root, "0.1.0", &payload("again"), |_| ()).is_err());
        assert!(remove(root).is_err());
        assert!(complete(root, "0.1.0"));
        drop(used);
        install(root, "0.1.0", &payload("again"), |_| ()).unwrap();
        assert_eq!(
            fs::read(version(root, "0.1.0").join(PROGRAM)).unwrap(),
            b"again"
        );
    }
}
