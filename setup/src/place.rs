//! Where Wisp belongs in Windows: folders, shortcuts and the list of programs.
use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Interface, PCWSTR};

/// The same name as in the browser. It joins its windows with the shortcut.
const APP: &str = "Wisp.Browser";
const LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Wisp";

pub struct Place {
    pub root: PathBuf,
    start: PathBuf,
    desktop: PathBuf,
    /// Tests write below a key of their own.
    keys: String,
}

fn known(id: &windows::core::GUID) -> io::Result<PathBuf> {
    // SAFETY: Windows allocates the text, which is freed after it was copied.
    unsafe {
        let text = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None)?;
        let path = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        path.map(PathBuf::from).map_err(io::Error::other)
    }
}

impl Place {
    /// `root` is where the program is, or will be.
    pub fn new(root: Option<PathBuf>) -> io::Result<Self> {
        if let Some(test) = std::env::var_os("WISP_SETUP_TEST").map(PathBuf::from) {
            let name = test.file_name().unwrap_or_default().to_string_lossy();
            return Ok(Self {
                root: root.unwrap_or_else(|| test.join("Wisp")),
                start: test.join("Start"),
                desktop: test.join("Desktop"),
                keys: format!(r"Software\WispSetupTest\{name}\"),
            });
        }
        Ok(Self {
            root: match root {
                Some(root) => root,
                None => known(&FOLDERID_LocalAppData)?.join(r"Programs\Wisp"),
            },
            start: known(&FOLDERID_Programs)?,
            desktop: known(&FOLDERID_Desktop)?,
            keys: String::new(),
        })
    }

    fn set(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
        let key = HSTRING::from(format!("{}{key}", self.keys));
        let (name, value) = (HSTRING::from(name), HSTRING::from(value));
        let size = (value.len() as u32 + 1) * 2;
        // SAFETY: The texts are terminated and live through the call.
        let result = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                REG_SZ.0,
                Some(PCWSTR(value.as_ptr()).0.cast()),
                size,
            )
        };
        result.ok().map_err(Into::into)
    }
    fn set_number(&self, key: &str, name: &str, value: u32) -> io::Result<()> {
        let key = HSTRING::from(format!("{}{key}", self.keys));
        let name = HSTRING::from(name);
        // SAFETY: The value lives through the call.
        let result = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                REG_DWORD.0,
                Some((&raw const value).cast()),
                4,
            )
        };
        result.ok().map_err(Into::into)
    }
    fn get(&self, key: &str, name: &str) -> Option<String> {
        let key = HSTRING::from(format!("{}{key}", self.keys));
        let name = HSTRING::from(name);
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: Windows writes at most `size` bytes.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let used = (size as usize / 2).saturating_sub(1).min(text.len());
        result
            .is_ok()
            .then(|| String::from_utf16_lossy(&text[..used]))
    }
    fn erase(&self, key: &str) {
        let key = HSTRING::from(format!("{}{key}", self.keys));
        // SAFETY: The name is terminated.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) };
    }

    pub fn known_to_windows(&self) -> bool {
        self.get(LIST, "UninstallString").is_some()
    }

    /// Shortcuts and the entry in the list of installed programs.
    pub fn register(&self, version: &str, bytes: u64, desktop: bool) -> io::Result<()> {
        let starter = self.root.join(crate::STARTER);
        self.shortcut(&self.start, &starter)?;
        if desktop {
            self.shortcut(&self.desktop, &starter)?;
        }
        let program = starter.display().to_string();
        let folder = self.root.display().to_string();
        for (name, value) in [
            ("DisplayName", "Wisp"),
            ("DisplayVersion", version),
            ("DisplayIcon", &program),
            ("Publisher", "Wisp"),
            ("InstallLocation", &folder),
            ("UninstallString", &format!("\"{program}\" --uninstall")),
            (
                "QuietUninstallString",
                &format!("\"{program}\" --uninstall --silent"),
            ),
        ] {
            self.set(LIST, name, value)?;
        }
        self.set_number(LIST, "NoModify", 1)?;
        self.set_number(LIST, "NoRepair", 1)?;
        self.set_number(LIST, "EstimatedSize", (bytes / 1024) as u32)
    }

    fn shortcut(&self, folder: &Path, program: &Path) -> io::Result<()> {
        std::fs::create_dir_all(folder)?;
        let file = HSTRING::from(folder.join("Wisp.lnk").as_os_str());
        // SAFETY: COM is started on this thread and every text lives through its call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(program.as_os_str()))?;
            link.SetWorkingDirectory(&HSTRING::from(self.root.as_os_str()))?;
            link.SetDescription(&HSTRING::from("Wisp 瀏覽器"))?;
            let store: IPropertyStore = link.cast()?;
            let key: PROPERTYKEY = PKEY_AppUserModel_ID;
            store.SetValue(&key, &PROPVARIANT::from(APP))?;
            store.Commit()?;
            link.cast::<IPersistFile>()?.Save(&file, true)?;
        }
        Ok(())
    }

    /// Take back everything that `register` and the browser have told Windows.
    pub fn unregister(&self) {
        for folder in [&self.start, &self.desktop] {
            let _ = std::fs::remove_file(folder.join("Wisp.lnk"));
        }
        self.erase(LIST);
        // The browser registers itself when the user makes it the default. That may
        // have been another copy, which then keeps its entry.
        let command = r"Software\Classes\WispURL\shell\open\command";
        let own = self.root.join(crate::STARTER).display().to_string();
        if self.get(command, "").is_some_and(|c| c.contains(&own)) {
            self.erase(r"Software\Classes\WispURL");
            self.erase(r"Software\Clients\StartMenuInternet\Wisp");
            let key = HSTRING::from(format!(r"{}Software\RegisteredApplications", self.keys));
            // SAFETY: Both names are terminated.
            let _ =
                unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, windows::core::w!("Wisp")) };
        }
        self.erase(r"Software\Classes\AppUserModelId\Wisp.Browser");
    }
}
