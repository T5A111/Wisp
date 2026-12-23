//! Every user has a folder with settings, bookmarks, history, logins and site data of
//! their own, and a process of their own. The first user keeps the folder that Wisp
//! has always used, so nothing had to move.
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

pub const FIRST: &str = "default";
pub const COLORS: usize = 6;
const ABOUT: &str = "user.txt";
const WINDOW: &str = "window.txt";
const LAST: &str = "last-user.txt";

static CURRENT: OnceLock<String> = OnceLock::new();
static LOCK: Mutex<Option<File>> = Mutex::new(None);
static CAPTION: RwLock<String> = RwLock::new(String::new());

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub color: usize,
}

impl User {
    pub fn initial(&self) -> String {
        let first = self.name.chars().next();
        first.map_or_else(String::new, |c| c.to_uppercase().collect())
    }
}

pub fn root() -> Option<PathBuf> {
    // Tests must not touch what the user of this computer has.
    if cfg!(test) {
        return std::env::var_os("WISP_TEST_USERS").map(PathBuf::from);
    }
    // Another place for all data, for example on a portable drive.
    if let Some(root) = std::env::var_os("WISP_DATA").map(PathBuf::from)
        && root.is_absolute()
    {
        return Some(root);
    }
    Some(dirs::data_local_dir()?.join("Wisp"))
}

pub fn current() -> &'static str {
    CURRENT.get().map_or(FIRST, String::as_str)
}

pub fn folder(id: &str) -> Option<PathBuf> {
    Some(folder_in(&root()?, id))
}

/// Folder names come from Wisp alone. Anything else could lead out of the root.
fn valid(id: &str) -> bool {
    id == FIRST
        || (1..=16).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn folder_in(root: &Path, id: &str) -> PathBuf {
    if id == FIRST || !valid(id) {
        root.to_owned()
    } else {
        root.join("Users").join(id)
    }
}

/// A name that can be shown, or nothing.
pub fn clean(name: &str) -> Option<String> {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    (!name.is_empty()).then_some(name)
}

fn read(root: &Path, id: &str) -> Option<User> {
    let raw = fs::read_to_string(folder_in(root, id).join(ABOUT)).ok();
    if raw.is_none() && id != FIRST {
        return None;
    }
    let raw = raw.unwrap_or_default();
    let (color, name) = raw.split_once('\n').unwrap_or(("0", ""));
    Some(User {
        id: id.into(),
        name: clean(name).unwrap_or_else(|| "預設使用者".into()),
        color: color.trim().parse::<usize>().unwrap_or(0) % COLORS,
    })
}

fn write(folder: &Path, name: &str, color: usize) -> io::Result<()> {
    fs::write(folder.join(ABOUT), format!("{}\n{name}", color % COLORS))
}

fn others(root: &Path) -> Vec<String> {
    let entries = root.join("Users").read_dir().into_iter().flatten();
    let mut ids: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| id != FIRST && valid(id))
        .collect();
    // The names hold the time of creation.
    ids.sort_by_key(|id| (id.len(), id.clone()));
    ids
}

fn list_in(root: &Path) -> Vec<User> {
    std::iter::once(FIRST.to_owned())
        .chain(others(root))
        .filter_map(|id| read(root, &id))
        .collect()
}

pub fn list() -> Vec<User> {
    root().map_or_else(
        || read(Path::new(""), FIRST).into_iter().collect(),
        |root| list_in(&root),
    )
}

fn taken(root: &Path, name: &str, except: &str) -> bool {
    list_in(root)
        .iter()
        .any(|u| u.id != except && u.name.to_lowercase() == name.to_lowercase())
}

fn invalid(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text)
}

fn create_in(root: &Path, name: &str, color: usize) -> io::Result<User> {
    let name = clean(name).ok_or_else(|| invalid("請輸入名稱"))?;
    if taken(root, &name, "") {
        return Err(invalid("已經有同名的使用者"));
    }
    let mut stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |t| t.as_millis() as u64);
    let folder = root.join("Users");
    fs::create_dir_all(&folder)?;
    let id = loop {
        let id = format!("{stamp:x}");
        // The folder appears complete, or not at all.
        let draft = folder.join(format!("new-{id}"));
        match fs::create_dir(&draft) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                stamp += 1;
                continue;
            }
            Err(e) => return Err(e),
        }
        let done = write(&draft, &name, color).and_then(|()| {
            if folder.join(&id).exists() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(&draft, folder.join(&id))
        });
        match done {
            Ok(()) => break id,
            Err(e) => {
                let _ = fs::remove_dir_all(&draft);
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
                stamp += 1;
            }
        }
    };
    read(root, &id).ok_or_else(|| io::ErrorKind::NotFound.into())
}

pub fn create(name: &str, color: usize) -> io::Result<User> {
    let user = create_in(&root().ok_or(io::ErrorKind::NotFound)?, name, color)?;
    name_window();
    Ok(user)
}

/// A name nobody has yet, close to the wanted one.
pub fn free_name(wanted: &str) -> String {
    let wanted = clean(wanted).unwrap_or_else(|| "使用者".into());
    let users = list();
    let free = |name: &str| {
        users
            .iter()
            .all(|u| u.name.to_lowercase() != name.to_lowercase())
    };
    if free(&wanted) {
        return wanted;
    }
    let short: String = wanted.chars().take(20).collect();
    (2..)
        .map(|n| format!("{short} {n}"))
        .find(|name| free(name))
        .unwrap()
}

fn change_in(root: &Path, id: &str, name: &str, color: usize) -> io::Result<()> {
    let name = clean(name).ok_or_else(|| invalid("請輸入名稱"))?;
    if taken(root, &name, id) {
        return Err(invalid("已經有同名的使用者"));
    }
    if read(root, id).is_none() {
        return Err(io::ErrorKind::NotFound.into());
    }
    write(&folder_in(root, id), &name, color)
}

pub fn change(id: &str, name: &str, color: usize) -> io::Result<()> {
    change_in(&root().ok_or(io::ErrorKind::NotFound)?, id, name, color)?;
    name_window();
    Ok(())
}

fn lock(folder: &Path) -> io::Result<Option<File>> {
    // Servo's folder, because earlier versions hold the same file.
    let folder = folder.join("Servo");
    fs::create_dir_all(&folder)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("profile.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

fn remove_in(root: &Path, id: &str) -> io::Result<()> {
    if id == FIRST || !valid(id) || id == current() || read(root, id).is_none() {
        return Err(invalid("這位使用者不能刪除"));
    }
    let folder = folder_in(root, id);
    let Some(held) = lock(&folder)? else {
        return Err(invalid("請先關閉這位使用者的 Wisp 視窗"));
    };
    // From here on the user is gone, even when a file cannot be removed yet.
    fs::remove_file(folder.join(ABOUT))?;
    drop(held);
    let _ = fs::remove_dir_all(&folder);
    Ok(())
}

pub fn remove(id: &str) -> io::Result<()> {
    remove_in(&root().ok_or(io::ErrorKind::NotFound)?, id)?;
    #[cfg(windows)]
    super::credentials::forget(id)?;
    name_window();
    Ok(())
}

/// Finish deletions that were interrupted.
fn sweep(root: &Path) {
    for id in others(root) {
        let folder = folder_in(root, &id);
        if !folder.join(ABOUT).exists() && matches!(lock(&folder), Ok(Some(_))) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// Choose the user of this process: the wanted one, else the last one.
pub fn enter(wanted: Option<&str>) {
    let id = root().map_or_else(
        || FIRST.into(),
        |root| {
            sweep(&root);
            let last = fs::read_to_string(root.join(LAST)).unwrap_or_default();
            let known = |id: &str| valid(id) && read(&root, id).is_some();
            let open = |id: &str| window_in(&folder_in(&root, id)).is_some();
            let mut choices = vec![last.trim().to_owned()];
            // A link goes to a window that is open, if there is any.
            if wanted.is_none() && !open(last.trim()) {
                let running = list_in(&root).into_iter().map(|u| u.id);
                choices.splice(0..0, running.filter(|id| open(id)));
            }
            wanted
                .map(str::to_owned)
                .into_iter()
                .chain(choices)
                .find(|id| known(id))
                .unwrap_or_else(|| FIRST.into())
        },
    );
    let _ = CURRENT.set(id);
    name_window();
}

fn name_window() {
    let users = list();
    let name = users.iter().find(|u| u.id == current());
    *CAPTION.write().unwrap() = match name {
        Some(user) if users.len() > 1 => format!("Wisp（{}）", user.name),
        _ => "Wisp".into(),
    };
}

/// The name of the browser in window titles, with the user if there are several.
pub fn caption() -> String {
    let caption = CAPTION.read().unwrap();
    if caption.is_empty() {
        "Wisp".into()
    } else {
        caption.clone()
    }
}

pub fn title(page: &str) -> String {
    format!("{page} — {}", caption())
}

pub enum Claim {
    Ready,
    /// The user's window was already open and is now in front.
    Shown,
    Busy,
}

/// One process at a time may use the folder of a user. A window that is already open
/// gets the address instead.
pub fn claim(url: Option<&url::Url>) -> io::Result<Claim> {
    let root = root().ok_or(io::ErrorKind::NotFound)?;
    let folder = folder_in(&root, current());
    let begin = Instant::now();
    loop {
        if let Some(file) = lock(&folder)? {
            let _ = fs::remove_file(folder.join(WINDOW));
            *LOCK.lock().unwrap() = Some(file);
            if let Err(e) = fs::write(root.join(LAST), current()) {
                eprintln!("Last user: {e}");
            }
            return Ok(Claim::Ready);
        }
        // A window that is about to close does not take it.
        #[cfg(windows)]
        if let Some((process, window)) = window_in(&folder)
            && super::inbox::deliver(process, url)
        {
            show(window);
            return Ok(Claim::Shown);
        }
        #[cfg(not(windows))]
        let _ = url;
        // The other window may just be opening, or still saving after it closed.
        if begin.elapsed() > Duration::from_secs(12) {
            return Ok(Claim::Busy);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The lock taken by `claim`. Its owner keeps it until everything is saved.
pub fn take_lock() -> Option<File> {
    LOCK.lock().unwrap().take()
}

/// Let other processes find this window.
#[cfg(windows)]
pub fn opened(window: &winit::window::Window) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
        && let Some(folder) = folder(current())
    {
        let text = format!("{} {}", std::process::id(), handle.hwnd.get());
        if let Err(e) = fs::write(folder.join(WINDOW), text) {
            eprintln!("Window: {e}");
        }
    }
}

/// The window is about to close. A new process must not rely on it any longer.
pub fn closing() {
    // A private window is not the window of its user.
    if !super::private::on()
        && let Some(folder) = folder(current())
    {
        let _ = fs::remove_file(folder.join(WINDOW));
    }
}

/// The process and the window of a user, if there is one.
#[cfg(windows)]
fn window_in(folder: &Path) -> Option<(u32, isize)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let raw = fs::read_to_string(folder.join(WINDOW)).ok()?;
    let (process, window) = raw.split_once(' ')?;
    let (process, window) = (process.parse().ok()?, window.parse::<isize>().ok()?);
    let mut owner = 0;
    // SAFETY: The call accepts any handle value and fails for one that is gone. The
    // process is compared because Windows reuses handles.
    let found = unsafe { GetWindowThreadProcessId(window as _, &mut owner) } != 0;
    (found && owner == process).then_some((process, window))
}
#[cfg(not(windows))]
fn window_in(_: &Path) -> Option<(u32, isize)> {
    None
}

/// The process that the user started may bring a window to the front.
#[cfg(windows)]
fn show(window: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
    };
    let window = window as _;
    // SAFETY: These calls accept any handle value and fail for one that is gone.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindowAsync(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
}

/// Start again once this process has ended, with a new version if there is one.
pub fn restart() {
    if cfg!(test) {
        return;
    }
    let start = || {
        std::process::Command::new(super::install::starter()?)
            .arg(format!("--after={}", std::process::id()))
            .arg(format!("--user={}", current()))
            .spawn()
    };
    if let Err(e) = start() {
        eprintln!("Restart: {e}");
    }
}

/// Delete everything that Wisp keeps on this computer. The installer asked the user.
#[cfg(windows)]
pub fn erase_everything() -> io::Result<()> {
    // Another place may hold more than Wisp put there.
    if std::env::var_os("WISP_DATA").is_some() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let root = root().ok_or(io::ErrorKind::NotFound)?;
    if !root.exists() {
        return Ok(());
    }
    let users: Vec<String> = list_in(&root).into_iter().map(|u| u.id).collect();
    let mut locks = vec![];
    for id in &users {
        let folder = folder_in(&root, id);
        locks.push(lock(&folder)?.ok_or(io::ErrorKind::ResourceBusy)?);
    }
    super::credentials::forget_all(&users)?;
    drop(locks);
    fs::remove_dir_all(root)
}

/// Open the window of a user, in a process of its own.
pub fn open(id: &str) -> io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg(format!("--user={id}"))
        .spawn()
        .map(drop)
}

#[test]
fn users_have_folders_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let first = &list_in(root)[0];
    assert_eq!(
        (first.id.as_str(), first.name.as_str()),
        (FIRST, "預設使用者")
    );
    assert_eq!(folder_in(root, FIRST), root);

    let work = create_in(root, "  工作\n ", 2).unwrap();
    assert_eq!((work.name.as_str(), work.color), ("工作", 2));
    let play = create_in(root, "Play", 9).unwrap();
    assert!(play.id != work.id && play.color == 3);
    assert!(create_in(root, "play", 0).is_err());
    assert!(create_in(root, " \t", 0).is_err());
    assert_eq!(list_in(root).len(), 3);

    change_in(root, FIRST, "我", 1).unwrap();
    assert!(change_in(root, &work.id, "我", 0).is_err());
    change_in(root, &work.id, "公司", 4).unwrap();
    let names: Vec<_> = list_in(root).into_iter().map(|u| u.name).collect();
    assert_eq!(names, ["我", "公司", "Play"]);

    // A running user, the first user and paths cannot be deleted.
    let held = lock(&folder_in(root, &work.id)).unwrap().unwrap();
    assert!(remove_in(root, &work.id).is_err());
    drop(held);
    for id in [FIRST, "..", "../..", "a/b", "", "C:"] {
        assert!(remove_in(root, id).is_err(), "{id}");
    }
    assert_eq!(folder_in(root, "../.."), root);
    fs::write(root.join("kept.txt"), "x").unwrap();
    remove_in(root, &work.id).unwrap();
    assert!(!folder_in(root, &work.id).exists());
    assert!(root.join("kept.txt").exists() && folder_in(root, &play.id).exists());

    // An interrupted deletion is finished, a user is not.
    fs::remove_file(folder_in(root, &play.id).join(ABOUT)).unwrap();
    let kept = create_in(root, "Kept", 0).unwrap();
    sweep(root);
    assert!(!folder_in(root, &play.id).exists() && folder_in(root, &kept.id).exists());
}

/// The part of a second start, run by the desktop test in a process of its own.
#[cfg(windows)]
#[test]
#[ignore = "started by users_and_backups"]
fn second_start() {
    enter(std::env::var("WISP_TEST_SECOND").ok().as_deref());
    let url = std::env::var("WISP_TEST_LINK").ok();
    let url = url.map(|url| url::Url::parse(&url).unwrap());
    let claim = match claim(url.as_ref()).unwrap() {
        Claim::Ready => "ready",
        Claim::Shown => "shown",
        Claim::Busy => "busy",
    };
    println!("second {} {claim}", current());
}
