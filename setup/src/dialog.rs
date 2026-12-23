//! The few questions of the installer, as dialogs of Windows.
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK, PostMessageW};
use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR, w};

const YES: i32 = 101;

struct Page<'a> {
    title: &'a str,
    text: &'a str,
    /// The first one is the default.
    buttons: &'a [(i32, &'a str)],
    /// A check box, and whether it is checked.
    check: Option<(&'a str, bool)>,
    icon: PCWSTR,
    flags: TASKDIALOG_FLAGS,
    callback: PFTASKDIALOGCALLBACK,
}

impl Page<'_> {
    fn show(&self) -> Option<(i32, bool)> {
        let (title, text) = (HSTRING::from(self.title), HSTRING::from(self.text));
        let check = self.check.map(|(text, _)| HSTRING::from(text));
        let labels: Vec<_> = self.buttons.iter().map(|b| HSTRING::from(b.1)).collect();
        let buttons: Vec<_> = self
            .buttons
            .iter()
            .zip(&labels)
            .map(|((id, _), text)| TASKDIALOG_BUTTON {
                nButtonID: *id,
                pszButtonText: PCWSTR(text.as_ptr()),
            })
            .collect();
        let mut flags = self.flags | TDF_SIZE_TO_CONTENT;
        if self.check.is_some_and(|(_, on)| on) {
            flags |= TDF_VERIFICATION_FLAG_CHECKED;
        }
        let mut config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: flags,
            pszWindowTitle: w!("Wisp"),
            pszMainInstruction: PCWSTR(title.as_ptr()),
            pszContent: PCWSTR(text.as_ptr()),
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: self.buttons.first().map_or(0, |b| b.0),
            pfCallback: self.callback,
            ..Default::default()
        };
        config.Anonymous1.pszMainIcon = self.icon;
        if let Some(check) = &check {
            config.pszVerificationText = PCWSTR(check.as_ptr());
        }
        // The icon is a resource of this program.
        // SAFETY: Asks for the handle of this program itself.
        if let Ok(own) =
            unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()) }
        {
            config.hInstance = own.into();
        }
        let (mut button, mut on) = (0, BOOL(0));
        // SAFETY: Every text and button lives until the dialog has closed.
        unsafe { TaskDialogIndirect(&config, Some(&mut button), None, Some(&mut on)) }.ok()?;
        Some((button, on.as_bool()))
    }
}

/// The first icon of this program.
const OWN: PCWSTR = PCWSTR(1 as _);

fn page<'a>(title: &'a str, text: &'a str, buttons: &'a [(i32, &'a str)]) -> Page<'a> {
    Page {
        title,
        text,
        buttons,
        check: None,
        icon: OWN,
        flags: TDF_ALLOW_DIALOG_CANCELLATION,
        callback: None,
    }
}

pub fn error(text: &str) {
    let mut page = page("無法完成", text, &[(IDOK.0, "關閉")]);
    page.icon = TD_ERROR_ICON;
    page.show();
}

/// Whether to install, and whether to put a shortcut on the desktop.
pub fn ask(version: &str, old: Option<&str>, newer: bool, root: &Path) -> Option<bool> {
    let (title, text, button) = match old {
        Some(old) if newer => (
            format!("改用較舊的 Wisp {version}？"),
            format!("目前安裝的是 {old}。較舊的版本可能無法讀取新版儲存的資料。"),
            "改用舊版",
        ),
        Some(old) if old == version => (
            format!("重新安裝 Wisp {version}？"),
            "書籤、密碼與設定都會保留。請先關閉所有 Wisp 視窗。".to_owned(),
            "重新安裝",
        ),
        Some(old) => (
            format!("更新到 Wisp {version}？"),
            format!("目前安裝的是 {old}。書籤、密碼與設定都會保留。"),
            "更新",
        ),
        None => (
            format!("安裝 Wisp {version}"),
            format!(
                "只為目前的 Windows 使用者安裝，不需要系統管理員權限。\n\n{}",
                root.display()
            ),
            "安裝",
        ),
    };
    let buttons = [(YES, button), (IDCANCEL.0, "取消")];
    let mut page = page(&title, &text, &buttons);
    page.check = Some(("在桌面建立捷徑", old.is_none()));
    page.show().filter(|(id, _)| *id == YES).map(|(_, on)| on)
}

static PERCENT: AtomicU32 = AtomicU32::new(0);
const DONE: u32 = 1000;

unsafe extern "system" fn working(
    window: HWND,
    message: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    _: LPARAM,
    _: isize,
) -> HRESULT {
    let post = |message: TASKDIALOG_MESSAGES, button: usize, value: isize| {
        // SAFETY: The dialog calls this itself, so its window exists.
        let _ = unsafe {
            PostMessageW(
                Some(window),
                message.0 as u32,
                WPARAM(button),
                LPARAM(value),
            )
        };
    };
    let cancel = IDCANCEL.0 as usize;
    match message {
        TDN_CREATED => post(TDM_ENABLE_BUTTON, cancel, 0),
        // Copying cannot be interrupted. Only the end closes the dialog.
        TDN_BUTTON_CLICKED if PERCENT.load(Ordering::Acquire) < DONE => {
            return windows::Win32::Foundation::S_FALSE;
        }
        TDN_TIMER => {
            let now = PERCENT.load(Ordering::Acquire);
            if now >= DONE {
                post(TDM_ENABLE_BUTTON, cancel, 1);
                post(TDM_CLICK_BUTTON, cancel, 0);
            } else {
                post(TDM_SET_PROGRESS_BAR_POS, now as usize, 0);
            }
        }
        _ => {}
    }
    S_OK
}

/// Show how far the work is. It runs on another thread, so that Windows can draw.
pub fn progress(
    work: impl FnOnce(&dyn Fn(u32)) -> std::io::Result<()> + Send + 'static,
) -> std::io::Result<()> {
    PERCENT.store(0, Ordering::Release);
    let worker = std::thread::spawn(move || {
        struct End;
        impl Drop for End {
            fn drop(&mut self) {
                PERCENT.store(DONE, Ordering::Release);
            }
        }
        let _end = End;
        work(&|percent| PERCENT.store(percent.min(100), Ordering::Release))
    });
    let mut page = page("正在安裝…", "這需要幾秒鐘。", &[(IDCANCEL.0, "取消")]);
    page.flags = TDF_SHOW_PROGRESS_BAR | TDF_CALLBACK_TIMER;
    page.callback = Some(working);
    page.show();
    worker
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("安裝程式發生錯誤")))
}

/// Whether to open the browser now.
pub fn finished() -> bool {
    let buttons = [(YES, "開啟 Wisp"), (IDCANCEL.0, "關閉")];
    let page = page("Wisp 已安裝", "可以從開始功能表開啟。", &buttons);
    page.show().is_some_and(|(id, _)| id == YES)
}

/// Whether to remove the program, and whether the data goes too.
pub fn leaving() -> Option<bool> {
    let buttons = [(YES, "解除安裝"), (IDCANCEL.0, "取消")];
    let mut page = page(
        "解除安裝 Wisp？",
        "請先關閉所有 Wisp 視窗。沒有勾選時，書籤、密碼與設定會留在這台電腦，重新安裝後可以繼續使用。",
        &buttons,
    );
    page.check = Some((
        "同時刪除所有使用者的書籤、密碼、紀錄與設定（無法復原）",
        false,
    ));
    page.show().filter(|(id, _)| *id == YES).map(|(_, on)| on)
}

pub fn gone(data: bool) {
    let text = if data {
        "資料也已刪除。"
    } else {
        "書籤、密碼與設定仍保留在這台電腦。"
    };
    page("Wisp 已解除安裝", text, &[(IDOK.0, "關閉")]).show();
}
