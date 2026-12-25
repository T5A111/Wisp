//! Connect page copy and paste to the system clipboard. Servo's default
//! delegate is an in-process string unless its `clipboard` feature is enabled.
use libservo::{ClipboardDelegate, StringRequest, WebView};
use script::clipboard_forms::{Forms, join, split};
use std::cell::Cell;
use std::rc::Weak;
use std::time::{Duration, Instant};

/// A paste shortcut covers the reads that the page makes while handling it.
const PASTE_TIME: Duration = Duration::from_secs(1);

// What pages copied last, in forms that the system does not know: the types that editors
// make up. With the text (for tests) or the number of the clipboard's state.
#[cfg(test)]
thread_local!(static KEPT: std::cell::RefCell<(String, Forms)> = const { std::cell::RefCell::new((String::new(), vec![])) });
#[cfg(windows)]
thread_local!(static LAST: std::cell::RefCell<(u32, Forms)> = const { std::cell::RefCell::new((0, vec![])) });
#[cfg(windows)]
const HTML: &str = "text/html";
/// Some programs copy whole documents with all their styles.
#[cfg(windows)]
const LONGEST: usize = 8 << 20;

// Desktop tests must never read or replace the user's clipboard.
#[cfg(test)]
thread_local!(pub static MEMORY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });

pub struct PageClipboard {
    pub(super) owner: Weak<super::delegate::Delegate>,
    /// When the user last pressed a paste shortcut in the page.
    pub(super) pasted: Cell<Option<Instant>>,
}

impl PageClipboard {
    pub(super) fn new(owner: Weak<super::delegate::Delegate>) -> Self {
        Self {
            owner,
            pasted: Cell::new(None),
        }
    }
    /// Only panes on screen may exchange data with other applications.
    fn visible(&self, view: &WebView) -> bool {
        self.owner.upgrade().is_some_and(|d| d.shows(view.id()))
    }
}

impl ClipboardDelegate for PageClipboard {
    fn clear(&self, view: WebView) {
        if self.visible(&view) {
            let _ = write("");
        }
    }
    fn get_text(&self, view: WebView, request: StringRequest) {
        // The page waits synchronously for this answer, so always reply.
        if !self.visible(&view) {
            return request.failure("Clipboard unavailable to background pages".into());
        }
        // Servo uses the same request for a paste by the user and for a page
        // that calls readText(), which it does not check.
        let pasted = self.pasted.get();
        if pasted.is_some_and(|when| when.elapsed() < PASTE_TIME) {
            answer(request);
        } else if let Some(owner) = self.owner.upgrade() {
            owner.ask_to_read(view, request);
        }
    }
    fn set_text(&self, view: WebView, text: String) {
        if self.visible(&view) {
            if let Err(error) = write(&text) {
                eprintln!("Clipboard: {error}");
            }
        }
    }
}

pub(super) fn answer(request: StringRequest) {
    match read() {
        Ok(text) => request.success(text),
        Err(error) => request.failure(error),
    }
}

#[cfg(test)]
fn read() -> Result<String, String> {
    let plain = from_windows(&MEMORY.with_borrow(|text| text.clone()));
    let forms = KEPT.with_borrow(|(of, forms)| if *of == plain { forms.clone() } else { vec![] });
    Ok(join(&plain, &forms))
}
#[cfg(test)]
fn write(text: &str) -> Result<(), String> {
    let (plain, forms) = split(text);
    MEMORY.set(to_windows(plain));
    KEPT.set((from_windows(plain), forms));
    Ok(())
}

/// Web text uses LF. Windows applications exchange CRLF.
fn from_windows(text: &str) -> String {
    text.replace("\r\n", "\n")
}
fn to_windows(text: &str) -> String {
    from_windows(text).replace('\n', "\r\n")
}

#[cfg(all(windows, not(test)))]
use self::{system_read as read, system_write as write};
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn system_read() -> Result<String, String> {
    use clipboard_win::{Clipboard, Getter, formats, raw};
    let _open = Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    let mut plain = String::new();
    let has_plain = formats::Unicode.read_clipboard(&mut plain);
    let now = raw::seq_num().map_or(0, |n| n.get());
    let mut forms = LAST.with_borrow(|(at, forms)| if *at == now { forms.clone() } else { vec![] });
    if forms.is_empty()
        && let Some(format) = formats::Html::new()
    {
        let mut html = Vec::new();
        if format.read_clipboard(&mut html).is_ok() && html.len() <= LONGEST {
            forms.push((HTML.into(), String::from_utf8_lossy(&html).into_owned()));
        }
    }
    match has_plain {
        Err(error) if forms.is_empty() => Err(error.to_string()),
        _ => Ok(join(&from_windows(&plain), &forms)),
    }
}
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn system_write(text: &str) -> Result<(), String> {
    use clipboard_win::{Clipboard, Setter, formats, options, raw};
    let (plain, forms) = split(text);
    let open = Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    raw::empty().map_err(|e| e.to_string())?;
    if !plain.is_empty() {
        raw::set_string_with(&to_windows(plain), options::NoClear).map_err(|e| e.to_string())?;
    }
    if let Some((_, html)) = forms.iter().find(|(kind, _)| kind == HTML)
        && let Some(format) = formats::Html::new()
    {
        format.write_clipboard(html).map_err(|e| e.to_string())?;
    }
    drop(open);
    LAST.set((raw::seq_num().map_or(0, |n| n.get()), forms));
    Ok(())
}
#[cfg(all(not(windows), not(test)))]
fn read() -> Result<String, String> {
    Err("Clipboard is not supported on this platform".into())
}
#[cfg(all(not(windows), not(test)))]
fn write(_: &str) -> Result<(), String> {
    Err("Clipboard is not supported on this platform".into())
}

#[test]
fn line_endings_round_trip() {
    assert_eq!(to_windows("a\nb\r\nc"), "a\r\nb\r\nc");
    assert_eq!(from_windows("a\r\nb"), "a\nb");
}

/// On a clipboard of its own, as this process moves to a window station that nobody uses.
#[test]
#[cfg(windows)]
#[ignore = "moves the process to another window station"]
fn system_clipboard() {
    use clipboard_win::{Clipboard, Setter, formats, raw};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, s: *const u8) -> isize;
        fn SetProcessWindowStation(station: isize) -> i32;
    }
    // SAFETY: No name and no attributes are allowed.
    let own = unsafe { CreateWindowStationW(std::ptr::null(), 0, 0x37f, std::ptr::null()) };
    assert!(own != 0 && unsafe { SetProcessWindowStation(own) } != 0);
    let html = "<b>粗</b> x".to_owned();
    let forms = vec![
        ("a/own".to_owned(), "1".to_owned()),
        (HTML.into(), html.clone()),
    ];
    system_write(&join("粗 x\ny", &forms)).unwrap();
    assert_eq!(system_read().unwrap(), join("粗 x\ny", &forms));
    // As another program sees and writes it.
    assert_eq!(clipboard_win::get_clipboard_string().unwrap(), "粗 x\r\ny");
    let open = Clipboard::new_attempts(10).unwrap();
    raw::empty().unwrap();
    formats::Html::new()
        .unwrap()
        .write_clipboard(&html)
        .unwrap();
    drop(open);
    assert_eq!(system_read().unwrap(), join("", &[(HTML.into(), html)]));
    clipboard_win::set_clipboard_string("plain").unwrap();
    assert_eq!(system_read().unwrap(), "plain");
    system_write("").unwrap();
    assert!(system_read().is_err());
}
