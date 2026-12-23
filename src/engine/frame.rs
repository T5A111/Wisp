//! The frame of the window: none, except for the shadow of Windows.
//!
//! For the shadow, winit leaves the first row of the window to Windows, and moves the rest
//! down by one row without making it shorter. The last row is then outside the window, and the
//! graphics driver squeezes the picture to make it fit, which blurs everything in it. Here
//! the content ends where the window does.

use std::sync::OnceLock;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::WindowsAndMessaging::{
        CallWindowProcW, GWLP_WNDPROC, IsZoomed, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        WM_NCCALCSIZE, WNDPROC,
    },
};
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

/// What winit does with messages. It is the same for all its windows.
static WINIT: OnceLock<isize> = OnceLock::new();

/// To be called once for each window, before anything draws in it.
pub fn fit(window: &Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as HWND;
    // SAFETY: The window belongs to this thread, and `messages` lives as long as the program.
    unsafe {
        let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, messages as *const () as isize);
        WINIT.get_or_init(|| old);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Where the content goes in a window that is not maximised.
fn content(window: RECT, screen: Option<RECT>) -> RECT {
    let whole = screen.is_some_and(|s| {
        window.left <= s.left
            && window.top <= s.top
            && window.right >= s.right
            && window.bottom >= s.bottom
    });
    RECT {
        // A window on the whole screen has no shadow.
        top: window.top + i32::from(!whole),
        ..window
    }
}

unsafe extern "system" fn messages(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: `WINIT` holds what the window had before. For this message with a `w` that is not
    // zero, Windows passes a valid NCCALCSIZE_PARAMS.
    unsafe {
        let size = (msg == WM_NCCALCSIZE && w != 0).then_some(l as *mut NCCALCSIZE_PARAMS);
        let window = size.map(|s| (*s).rgrc[0]);
        let old = WINIT
            .get()
            .map(|p| std::mem::transmute::<isize, WNDPROC>(*p));
        let result = CallWindowProcW(old.flatten(), hwnd, msg, w, l);
        if let (Some(size), Some(window)) = (size, window)
            && IsZoomed(hwnd) == 0
        {
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            let monitor = MonitorFromRect(&window, MONITOR_DEFAULTTONEAREST);
            let screen = (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcMonitor);
            (*size).rgrc[0] = content(window, screen);
        }
        result
    }
}

#[test]
fn content_ends_with_the_window() {
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    let edges = |r: RECT| (r.left, r.top, r.right, r.bottom);
    let screen = Some(rect(0, 0, 1920, 1080));
    assert_eq!(
        edges(content(rect(130, 130, 1330, 930), screen)),
        (130, 131, 1330, 930)
    );
    assert_eq!(
        edges(content(rect(0, 0, 1920, 1080), screen)),
        (0, 0, 1920, 1080)
    );
}
