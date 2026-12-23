//! With files inside it is the installer. Without them it starts the installed version.
#![windows_subsystem = "windows"]
mod dialog;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::time::{Duration, Instant};
use wisp_setup::{PROGRAM, STARTER, State, choose, install, number, place::Place, proven, version};

/// The files are a resource of the program, so that it can be signed.
fn resource(name: windows::core::PCWSTR) -> Option<&'static [u8]> {
    use windows::Win32::System::LibraryLoader::*;
    use wisp_setup::RT_RCDATA;
    // SAFETY: Resources stay mapped as long as the program runs.
    unsafe {
        let found = FindResourceW(None, name, RT_RCDATA);
        if found.is_invalid() {
            return None;
        }
        let size = SizeofResource(None, found) as usize;
        let data = LockResource(LoadResource(None, found).ok()?);
        (!data.is_null() && size > 0).then(|| std::slice::from_raw_parts(data.cast(), size))
    }
}

struct Files {
    version: &'static str,
    bytes: u64,
    data: &'static [u8],
}

fn files() -> Option<Files> {
    let about = std::str::from_utf8(resource(windows::core::w!("ABOUT"))?).ok()?;
    let (version, bytes) = about.split_once(' ')?;
    Some(Files {
        version,
        bytes: bytes.parse().ok()?,
        data: resource(windows::core::w!("FILES"))?,
    })
}

fn main() -> ExitCode {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut flag = |name: &str| {
        let at = args.iter().position(|arg| arg == name);
        at.map(|at| args.remove(at)).is_some()
    };
    let result = if let Some(files) = files() {
        let silent = flag("--silent");
        let folder = args
            .iter()
            .position(|arg| arg == "--dir")
            .and_then(|at| args.get(at + 1))
            .map(PathBuf::from);
        setup(&files, folder, silent).map_err(|e| (e, silent))
    } else if flag("--uninstall") {
        let silent = flag("--silent");
        uninstall(silent).map_err(|e| (e, silent))
    } else {
        start(args).map_err(|e| (e, false))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err((e, silent)) => {
            if silent {
                eprintln!("{e}");
            } else {
                dialog::error(&e.to_string());
            }
            ExitCode::FAILURE
        }
    }
}

fn setup(files: &Files, folder: Option<PathBuf>, silent: bool) -> std::io::Result<()> {
    if folder.as_ref().is_some_and(|folder| !folder.is_absolute()) {
        return Err(std::io::Error::other("--dir 需要完整路徑"));
    }
    let place = Place::new(folder)?;
    let old = choose(&place.root);
    let newer = old
        .as_deref()
        .is_some_and(|old| number(old) > number(files.version));
    if silent {
        if newer {
            return Err(std::io::Error::other("已安裝較新的版本"));
        }
        install(&place.root, files.version, files.data, |_| ())?;
        let first = old.is_none();
        return place.register(files.version, files.bytes, first);
    }
    let Some(desktop) = dialog::ask(files.version, old.as_deref(), newer, &place.root) else {
        return Ok(());
    };
    let (root, total) = (place.root.clone(), files.bytes.max(1));
    let (name, data) = (files.version, files.data);
    dialog::progress(move |show| {
        install(&root, name, data, |done| {
            show((done * 100 / total).min(100) as u32)
        })
    })?;
    place.register(files.version, files.bytes, desktop)?;
    if dialog::finished() {
        Command::new(place.root.join(STARTER)).spawn()?;
    }
    Ok(())
}

fn here() -> std::io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    Ok(program.parent().unwrap_or(Path::new("")).to_owned())
}

fn uninstall(silent: bool) -> std::io::Result<()> {
    let root = here()?;
    let mut erase = false;
    if !silent {
        match dialog::leaving() {
            Some(choice) => erase = choice,
            None => return Ok(()),
        }
    }
    let place = Place::new(Some(root.clone()))?;
    if erase && let Some(name) = choose(&root) {
        // Only the browser knows where its passwords and users are.
        let program = version(&root, &name).join(PROGRAM);
        if !Command::new(program)
            .arg("--erase-data")
            .status()?
            .success()
        {
            return Err(std::io::Error::other(
                "無法刪除資料。請關閉所有 Wisp 視窗後再試，程式尚未移除",
            ));
        }
    }
    // The folder cannot be removed while it is the current one.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    wisp_setup::remove(&root)?;
    place.unregister();
    if !silent {
        dialog::gone(erase);
    }
    Ok(())
}

fn launch(root: &Path, name: &str, args: &[std::ffi::OsString]) -> std::io::Result<Child> {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let child = Command::new(version(root, name).join(PROGRAM))
        .args(args)
        .spawn()?;
    // The user started this program, and the browser continues for it.
    // SAFETY: The call takes a number and only fails if there is no such process.
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(child)
}

/// Wait for the end of the window that is to be replaced.
fn wait(process: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::*;
    // SAFETY: The handle is closed once, and a process that is gone gives none.
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(handle, 60_000);
            let _ = CloseHandle(handle);
        }
    }
}

fn start(mut args: Vec<std::ffi::OsString>) -> std::io::Result<()> {
    let number = |arg: &std::ffi::OsString| arg.to_str()?.strip_prefix("--after=")?.parse().ok();
    if let Some(process) = args.first().and_then(number) {
        args.remove(0);
        wait(process);
    }
    let root = here()?;
    let missing = || std::io::Error::other("找不到 Wisp 的檔案。請重新執行安裝程式");
    let name = choose(&root).ok_or_else(missing)?;
    let child = launch(&root, &name, &args);
    if proven(&root, &name) || State::read(&root).previous.is_empty() {
        return child.map(drop);
    }
    // The first start of a new version. Return to the last one if it fails.
    let failed = match child {
        Err(_) => true,
        Ok(mut child) => {
            let begin = Instant::now();
            loop {
                if let Some(status) = child.try_wait()? {
                    break !status.success() && !proven(&root, &name);
                }
                if proven(&root, &name) || begin.elapsed() > Duration::from_secs(90) {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    if failed && let Some(old) = wisp_setup::roll_back(&root, &name) {
        launch(&root, &old, &args)?;
    }
    Ok(())
}
