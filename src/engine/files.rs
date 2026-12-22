//! File pickers and dropped files. A page only ever receives files that the
//! user chose in the system dialog or released over that page.
use super::delegate::Event;
use libservo::{
    DevicePoint, FilePicker, InputEvent, JSValue, Key, KeyState, KeyboardEvent, NamedKey, WebView,
    WebViewId,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::{event_loop::EventLoopProxy, window::Window};

/// A drop only answers a picker that the page opens in response to it.
const DROP_TIME: Duration = Duration::from_secs(3);

struct Drop {
    view: WebViewId,
    paths: Vec<PathBuf>,
    since: Instant,
}

#[derive(Default)]
pub struct Files {
    /// The dialog is modal to the window, so there is at most one.
    open: RefCell<Option<(u64, FilePicker)>>,
    next: Cell<u64>,
    dropped: Rc<RefCell<Option<Drop>>>,
}

impl Files {
    pub fn ask(
        &self,
        view: &WebView,
        mut picker: FilePicker,
        window: &Window,
        proxy: &EventLoopProxy<Event>,
    ) {
        let dropped = self
            .dropped
            .take()
            .filter(|drop| drop.view == view.id() && drop.since.elapsed() < DROP_TIME);
        if let Some(mut drop) = dropped {
            if picker.select_directory() {
                return;
            }
            if !picker.allow_select_multiple() {
                drop.paths.truncate(1);
            }
            picker.select(&drop.paths);
            picker.submit();
            return;
        }
        // Dropping the picker tells the page that nothing was chosen.
        if self.open.borrow().is_some() {
            return;
        }
        #[cfg(windows)]
        {
            let token = self.next.get() + 1;
            self.next.set(token);
            let mut dialog = rfd::FileDialog::new().set_parent(window);
            let types: Vec<&str> = picker
                .filter_patterns()
                .iter()
                .map(|pattern| pattern.0.as_str())
                .collect();
            if !types.is_empty() {
                dialog = dialog
                    .add_filter("網頁接受的檔案", &types)
                    .add_filter("所有檔案", &["*"]);
            }
            let multiple = picker.allow_select_multiple();
            let folder = picker.select_directory();
            let proxy = proxy.clone();
            // The dialog runs its own message loop. Keep it off this thread, so
            // that pages and videos continue behind it.
            let started = std::thread::Builder::new()
                .name("FileDialog".into())
                .spawn(move || {
                    let paths = if folder {
                        dialog.pick_folder().map(|path| vec![path])
                    } else if multiple {
                        dialog.pick_files()
                    } else {
                        dialog.pick_file().map(|path| vec![path])
                    };
                    let _ = proxy.send_event(Event::Picked(token, paths));
                });
            if started.is_ok() {
                self.open.replace(Some((token, picker)));
            }
        }
        #[cfg(not(windows))]
        let _ = (window, proxy);
    }

    pub fn picked(&self, token: u64, paths: Option<Vec<PathBuf>>) {
        let Some((_, mut picker)) = self.open.borrow_mut().take_if(|(open, _)| *open == token)
        else {
            return;
        };
        match paths {
            Some(paths) => {
                picker.select(&paths);
                picker.submit();
            }
            None => picker.dismiss(),
        }
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.open.borrow().is_some()
    }

    /// Tell the page about files released at `point`.
    pub fn offer(&self, view: &WebView, point: DevicePoint, paths: Vec<PathBuf>) {
        self.dropped.replace(Some(Drop {
            view: view.id(),
            paths,
            since: Instant::now(),
        }));
        let script = format!(
            "(()=>{{const f=window[Symbol.for('wisp.files.drop')];return typeof f==='function'&&f({}/devicePixelRatio,{}/devicePixelRatio)}})()",
            point.x, point.y
        );
        let dropped = self.dropped.clone();
        let page = view.clone();
        view.evaluate_javascript(script, move |result| {
            if !matches!(result, Ok(JSValue::Boolean(true))) {
                dropped.take();
                return;
            }
            // files.js opens the picker when it receives this gesture.
            page.notify_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
                KeyState::Down,
                Key::Named(NamedKey::Unidentified),
            )));
        });
    }
}

/// The pointer relative to the window's content, in device pixels.
#[cfg(windows)]
pub fn cursor(window: &Window) -> Option<DevicePoint> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: The pointer refers to a live local variable.
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return None;
    }
    let origin = window.inner_position().ok()?;
    Some(DevicePoint::new(
        (point.x - origin.x) as f32,
        (point.y - origin.y) as f32,
    ))
}
