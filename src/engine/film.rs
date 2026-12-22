//! Pages in full screen, and keeping the display on while a video plays.
use super::delegate::Event;
use libservo::{Cursor, NamedCursor, WebView, WebViewId};
use winit::{event_loop::EventLoopProxy, window::CursorIcon};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The page asked, but its top document may not know yet.
    Asked,
    Entered,
    Left,
}

/// The page that fills the window. The native engine has no view.
pub struct Film {
    pub view: Option<WebViewId>,
    /// The window was not in full screen before.
    pub restore: bool,
}

/// Servo cannot tell the outer page when an embedded page from another site
/// enters or leaves full screen. Such a page fills its own frame instead, so
/// the window never stays in full screen with nothing to leave.
pub fn confirm(view: &WebView, proxy: EventLoopProxy<Event>) {
    let id = view.id();
    view.evaluate_javascript("document.fullscreenElement!==null", move |result| {
        if matches!(result, Ok(libservo::JSValue::Boolean(true))) {
            let _ = proxy.send_event(Event::Fullscreen(id, Change::Entered));
        }
    });
}

/// Ask whether a picture is playing. Sound alone lets the display sleep.
pub fn watching(view: &WebView, proxy: EventLoopProxy<Event>) {
    let id = view.id();
    view.evaluate_javascript(
        r#"(() => {
            const seen = d => [...d.querySelectorAll('video')].some(v =>
                !v.paused && !v.ended && v.getBoundingClientRect().width > 0) ||
                [...d.querySelectorAll('iframe')].some(f => {
                    try { return f.contentDocument && seen(f.contentDocument); }
                    catch (_) { return false; }
                });
            return seen(document);
        })()"#,
        move |result| {
            let on = matches!(result, Ok(libservo::JSValue::Boolean(true)));
            let _ = proxy.send_event(Event::Watching(id, on));
        },
    );
}

/// Windows drops the request by itself when Wisp exits.
pub fn keep_display(on: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::*;
        let flags = if on {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: The call takes no pointers and affects only this thread.
        unsafe { SetThreadExecutionState(flags) };
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// Windows rounds waits to 15.6 ms unless a program asks for more, which makes
/// movement uneven. Only ask while something moves, because it costs power.
pub fn fine_timers(on: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
        // SAFETY: The calls take no pointers, and every begin gets one end.
        unsafe {
            if on {
                timeBeginPeriod(1)
            } else {
                timeEndPeriod(1)
            }
        };
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// `None` hides the cursor, as players do while nobody moves the mouse.
pub fn cursor(cursor: Cursor) -> Option<CursorIcon> {
    let Cursor::Named(name) = cursor else {
        return Some(CursorIcon::Default);
    };
    Some(match name {
        NamedCursor::None => return None,
        NamedCursor::Default => CursorIcon::Default,
        NamedCursor::Pointer => CursorIcon::Pointer,
        NamedCursor::ContextMenu => CursorIcon::ContextMenu,
        NamedCursor::Help => CursorIcon::Help,
        NamedCursor::Progress => CursorIcon::Progress,
        NamedCursor::Wait => CursorIcon::Wait,
        NamedCursor::Cell => CursorIcon::Cell,
        NamedCursor::Crosshair => CursorIcon::Crosshair,
        NamedCursor::Text => CursorIcon::Text,
        NamedCursor::VerticalText => CursorIcon::VerticalText,
        NamedCursor::Alias => CursorIcon::Alias,
        NamedCursor::Copy => CursorIcon::Copy,
        NamedCursor::Move => CursorIcon::Move,
        NamedCursor::NoDrop => CursorIcon::NoDrop,
        NamedCursor::NotAllowed => CursorIcon::NotAllowed,
        NamedCursor::Grab => CursorIcon::Grab,
        NamedCursor::Grabbing => CursorIcon::Grabbing,
        NamedCursor::EResize => CursorIcon::EResize,
        NamedCursor::NResize => CursorIcon::NResize,
        NamedCursor::NeResize => CursorIcon::NeResize,
        NamedCursor::NwResize => CursorIcon::NwResize,
        NamedCursor::SResize => CursorIcon::SResize,
        NamedCursor::SeResize => CursorIcon::SeResize,
        NamedCursor::SwResize => CursorIcon::SwResize,
        NamedCursor::WResize => CursorIcon::WResize,
        NamedCursor::EwResize => CursorIcon::EwResize,
        NamedCursor::NsResize => CursorIcon::NsResize,
        NamedCursor::NeswResize => CursorIcon::NeswResize,
        NamedCursor::NwseResize => CursorIcon::NwseResize,
        NamedCursor::ColResize => CursorIcon::ColResize,
        NamedCursor::RowResize => CursorIcon::RowResize,
        NamedCursor::AllScroll => CursorIcon::AllScroll,
        NamedCursor::ZoomIn => CursorIcon::ZoomIn,
        NamedCursor::ZoomOut => CursorIcon::ZoomOut,
    })
}
