//! Connect page copy and paste to the system clipboard. Servo's default
//! delegate is an in-process string unless its `clipboard` feature is enabled.
use libservo::{ClipboardDelegate, StringRequest, WebView};
use std::cell::Cell;
use std::rc::Weak;
use std::time::{Duration, Instant};

/// A paste shortcut covers the reads that the page makes while handling it.
const PASTE_TIME: Duration = Duration::from_secs(1);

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
    Ok(from_windows(&MEMORY.with_borrow(|text| text.clone())))
}
#[cfg(test)]
fn write(text: &str) -> Result<(), String> {
    MEMORY.set(to_windows(text));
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
fn read() -> Result<String, String> {
    clipboard_win::get_clipboard_string()
        .map(|text| from_windows(&text))
        .map_err(|e| e.to_string())
}
#[cfg(all(windows, not(test)))]
fn write(text: &str) -> Result<(), String> {
    clipboard_win::set_clipboard_string(&to_windows(text)).map_err(|e| e.to_string())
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
