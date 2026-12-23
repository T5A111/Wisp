//! Where this Wisp was started from. The installer keeps every version in a folder of
//! its own, below a small program that starts the current one. See `setup`.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const STARTER: &str = "Wisp.exe";

pub struct Place {
    pub root: PathBuf,
    pub version: String,
}

fn find(program: &Path) -> Option<Place> {
    let folder = program.parent()?;
    let version = folder.file_name()?.to_str()?;
    number(version)?;
    let versions = folder.parent()?;
    let root = versions.parent()?;
    let fits = versions.file_name()? == "versions" && root.join(STARTER).is_file();
    fits.then(|| Place {
        root: root.to_owned(),
        version: version.to_owned(),
    })
}

/// Nothing if this copy does not come from the installer.
pub fn place() -> Option<&'static Place> {
    static PLACE: LazyLock<Option<Place>> = LazyLock::new(|| find(&std::env::current_exe().ok()?));
    PLACE.as_ref()
}

/// The terms of everything that Wisp uses. The installer brings them.
pub fn licenses() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.join("licenses");
    folder.is_dir().then_some(folder)
}

pub fn version() -> &'static str {
    place().map_or(env!("CARGO_PKG_VERSION"), |place| &place.version)
}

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

/// The program that others should start. It stays the same after an update.
pub fn starter() -> std::io::Result<PathBuf> {
    match place() {
        Some(place) => Ok(place.root.join(STARTER)),
        None => std::env::current_exe(),
    }
}

impl Place {
    /// What the installer noted: `current` or `broken`.
    pub fn noted(&self, what: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.root.join("state.txt")).ok()?;
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        let (_, version) = lines.find(|(key, _)| *key == what)?;
        number(version).map(|_| version.to_owned())
    }
}

/// This version works on this computer. Before that, a failure brings the last one back.
pub fn proven() {
    if let Some(place) = place() {
        let mark = place.root.join("versions").join(&place.version).join("ok");
        if !mark.exists()
            && let Err(e) = std::fs::write(mark, "")
        {
            eprintln!("Version: {e}");
        }
    }
}

#[test]
fn finds_the_installed_version() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join(r"versions\1.20.3\wisp.exe");
    assert!(find(&program).is_none());
    std::fs::write(dir.path().join(STARTER), "").unwrap();
    let place = find(&program).unwrap();
    assert_eq!(
        (place.root.as_path(), &*place.version),
        (dir.path(), "1.20.3")
    );
    assert!(find(&dir.path().join(r"versions\new\wisp.exe")).is_none());
    assert!(find(&dir.path().join(r"other\1.2.3\wisp.exe")).is_none());
    let text = "current=1.21.0\nprevious=1.20.3\nbroken=..\\x\n";
    std::fs::write(dir.path().join("state.txt"), text).unwrap();
    assert_eq!(place.noted("current").as_deref(), Some("1.21.0"));
    assert_eq!(place.noted("broken"), None);
}
