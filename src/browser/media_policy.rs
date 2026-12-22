//! Media goes on in background tabs, as in other browsers.
use libservo::WebView;

/// Stop a page that stays behind while the native view plays its site.
pub fn pause(view: &WebView) {
    view.evaluate_javascript(
        "document.querySelectorAll('audio,video').forEach(m => m.pause())",
        |_| {},
    );
}
