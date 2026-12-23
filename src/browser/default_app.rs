//! Tell Windows that Wisp can open web addresses. Which browser is the default is
//! decided by the user in the settings of Windows, programs cannot change it.
use std::io;
use std::ptr;
use windows_sys::Win32::System::Registry::*;

const CLASS: &str = "WispURL";
const CLIENT: &str = r"Software\Clients\StartMenuInternet\Wisp";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

/// Write one text under the current user. An empty name is the default value.
fn set(key: &str, name: &str, value: &str) -> io::Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    // SAFETY: All three texts are terminated and live through this call.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    })
}

fn get(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: The names are terminated and Windows writes at most `size` bytes.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let used = (size as usize / 2).saturating_sub(1);
    (code == 0).then(|| String::from_utf16_lossy(&text[..used.min(text.len())]))
}

fn register(root: &str, program: &str) -> io::Result<()> {
    let class = format!(r"{root}Software\Classes\{CLASS}");
    let client = format!("{root}{CLIENT}");
    let abilities = format!(r"{client}\Capabilities");
    let icon = format!("{program},0");
    for (key, name, value) in [
        (class.clone(), "", "Wisp 網頁"),
        (class.clone(), "URL Protocol", ""),
        (format!(r"{class}\DefaultIcon"), "", &icon),
        (
            format!(r"{class}\shell\open\command"),
            "",
            &format!("\"{program}\" \"%1\""),
        ),
        (client.clone(), "", "Wisp"),
        (format!(r"{client}\DefaultIcon"), "", &icon),
        (
            format!(r"{client}\shell\open\command"),
            "",
            &format!("\"{program}\""),
        ),
        (abilities.clone(), "ApplicationName", "Wisp"),
        (abilities.clone(), "ApplicationDescription", "Wisp 瀏覽器"),
        (abilities.clone(), "ApplicationIcon", &icon),
        (
            format!(r"{abilities}\StartMenu"),
            "StartMenuInternet",
            "Wisp",
        ),
        (format!(r"{abilities}\URLAssociations"), "http", CLASS),
        (format!(r"{abilities}\URLAssociations"), "https", CLASS),
        (
            format!(r"{root}Software\RegisteredApplications"),
            "Wisp",
            &format!(r"{CLIENT}\Capabilities"),
        ),
    ] {
        set(&key, name, value)?;
    }
    Ok(())
}

/// Whether links in other programs open in Wisp.
pub fn active() -> bool {
    let chosen = |scheme: &str| {
        let key = format!(
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}\UserChoice"
        );
        get(&key, "ProgId").as_deref() == Some(CLASS)
    };
    !cfg!(test) && chosen("http") && chosen("https")
}

/// Wisp was installed after it had been registered from another folder.
pub fn follow() {
    let test = cfg!(test) || std::env::var_os("WISP_SETUP_TEST").is_some();
    if test || super::install::place().is_none() {
        return;
    }
    let command = format!(r"Software\Classes\{CLASS}\shell\open\command");
    let Some(old) = get(&command, "") else {
        return;
    };
    if let Ok(program) = super::install::starter()
        && let Some(program) = program.to_str()
        && !old.contains(program)
        && let Err(e) = register("", program)
    {
        eprintln!("Registration: {e}");
    }
}

/// Offer Wisp to Windows and show the place where the user can choose it.
pub fn choose() -> io::Result<()> {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, a: *const u8, b: *const u8);
    }
    const ASSOCIATIONS_CHANGED: i32 = 0x0800_0000;
    if cfg!(test) {
        return Ok(());
    }
    let program = super::install::starter()?;
    let program = program.to_str().ok_or(io::ErrorKind::InvalidData)?;
    register("", program)?;
    // SAFETY: This event takes no items.
    unsafe { SHChangeNotify(ASSOCIATIONS_CHANGED, 0, ptr::null(), ptr::null()) };
    std::process::Command::new("explorer.exe")
        .arg("ms-settings:defaultapps?registeredAppUser=Wisp")
        .spawn()
        .map(drop)
}

#[test]
fn registration_stays_below_its_root() {
    let root = format!(r"Software\WispTest-{}", std::process::id());
    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let key = wide(&self.0);
            // SAFETY: The key is terminated and belongs to this test alone.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        }
    }
    let cleanup = Cleanup(root);
    let root = format!(r"{}\", cleanup.0);
    register(&root, r"C:\Some place\wisp.exe").unwrap();
    let command = format!(r"{root}Software\Classes\{CLASS}\shell\open\command");
    assert_eq!(
        get(&command, "").as_deref(),
        Some("\"C:\\Some place\\wisp.exe\" \"%1\"")
    );
    let abilities = get(&format!(r"{root}Software\RegisteredApplications"), "Wisp").unwrap();
    let schemes = format!(r"{root}{abilities}\URLAssociations");
    assert_eq!(get(&schemes, "https").as_deref(), Some(CLASS));
    assert!(get(&schemes, "ftp").is_none());
}
