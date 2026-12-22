//! Private windows run in their own process, so nothing is shared with the
//! ordinary profile. Pages are kept in Servo's in-memory storage. The few files
//! that Servo always creates go to a folder that is removed afterwards.
use std::fs::File;
use std::path::PathBuf;
use std::sync::OnceLock;

static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
const LOCK: &str = "in-use";

pub fn on() -> bool {
    FOLDER.get().is_some()
}

fn root() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("Wisp").join("Private"))
}

/// Remove folders whose process ended without cleaning up.
pub fn sweep() {
    let Some(entries) = root().and_then(|root| root.read_dir().ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        // A running process holds its lock. Folders are locked before use.
        let free = File::options()
            .write(true)
            .open(folder.join(LOCK))
            .is_ok_and(|lock| lock.try_lock().is_ok());
        if free {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Keep the returned lock until Servo has shut down.
pub fn enter() -> Option<File> {
    let prepared = root().and_then(|root| {
        let folder = root.join(std::process::id().to_string());
        std::fs::create_dir_all(&folder).ok()?;
        let lock = File::create(folder.join(LOCK)).ok()?;
        lock.try_lock().ok()?;
        // SAFETY: main calls this before it starts any thread.
        unsafe {
            std::env::set_var("TMP", &folder);
            std::env::set_var("TEMP", &folder);
        }
        Some((folder, lock))
    });
    servo_constellation::WISP_PRIVATE.store(true, std::sync::atomic::Ordering::Relaxed);
    let (folder, lock) = prepared.unzip();
    let _ = FOLDER.set(folder);
    lock
}

pub fn leave(lock: Option<File>) {
    drop(lock);
    if let Some(Some(folder)) = FOLDER.get() {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Open a private window in a new process.
pub fn open() -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg("--private")
        .arg(format!("--user={}", super::users::current()))
        .spawn()
        .map(drop)
}
