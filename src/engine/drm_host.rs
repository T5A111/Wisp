use super::{delegate::Event, router};
use crate::ui::layout::Viewport;
use url::Url;
use winit::{event_loop::EventLoopProxy, window::Window};

pub struct DrmHost {
    pub token: u64,
    #[cfg(windows)]
    child: wry::WebView,
    bounds: Viewport,
    visible: bool,
    /// Since when a view without a visible tab has been silent.
    pub quiet: Option<std::time::Instant>,
}

#[cfg(windows)]
fn rect(v: Viewport) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(v.x as i32, v.y as i32).into(),
        size: wry::dpi::PhysicalSize::new(v.size.width.max(1), v.size.height.max(1)).into(),
    }
}

/// WebView2 only fills its own area and leaves the window to its host.
#[cfg(windows)]
fn watch_fullscreen(child: &wry::WebView, token: u64, proxy: EventLoopProxy<Event>) {
    use wry::WebViewExtWindows;
    let handler = webview2_com::ContainsFullScreenElementChangedEventHandler::create(Box::new(
        move |view, _| {
            let mut on = Default::default();
            if let Some(view) = view {
                // SAFETY: The callback runs on the UI thread with a live view.
                unsafe { view.ContainsFullScreenElement(&mut on)? };
                let _ = proxy.send_event(Event::NativeFullscreen(token, on.as_bool()));
            }
            Ok(())
        },
    ));
    let mut registration = 0;
    // SAFETY: Both pointers outlive the call. The view keeps the handler.
    let _ = unsafe {
        child
            .webview()
            .add_ContainsFullScreenElementChanged(&handler, &mut registration)
    };
}

#[cfg(windows)]
fn sounding(view: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::Interface;
    let mut on = Default::default();
    // SAFETY: The view is live and the pointer outlives the call.
    view.cast::<ICoreWebView2_8>()
        .and_then(|view| unsafe { view.IsDocumentPlayingAudio(&mut on) })
        .is_ok_and(|()| on.as_bool())
}

#[cfg(windows)]
fn watch_sound(child: &wry::WebView, token: u64, proxy: EventLoopProxy<Event>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let handler = webview2_com::IsDocumentPlayingAudioChangedEventHandler::create(Box::new(
        move |view, _| {
            if let Some(view) = view {
                let _ = proxy.send_event(Event::NativeSound(token, sounding(&view)));
            }
            Ok(())
        },
    ));
    let mut registration = 0;
    if let Ok(view) = child.webview().cast::<ICoreWebView2_8>() {
        // SAFETY: Both pointers outlive the call. The view keeps the handler.
        let _ = unsafe { view.add_IsDocumentPlayingAudioChanged(&handler, &mut registration) };
    }
}

impl DrmHost {
    pub fn mute(&self, on: bool) {
        #[cfg(windows)]
        {
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
            use windows::core::Interface;
            use wry::WebViewExtWindows;
            if let Ok(view) = self.child.webview().cast::<ICoreWebView2_8>() {
                // SAFETY: The view is live.
                let _ = unsafe { view.SetIsMuted(on) };
            }
        }
        #[cfg(not(windows))]
        let _ = on;
    }
    pub fn playing(&self) -> bool {
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows;
            sounding(&self.child.webview())
        }
        #[cfg(not(windows))]
        false
    }
    pub fn load(&self, url: &Url) {
        #[cfg(windows)]
        let _ = self.child.load_url(url.as_str());
        #[cfg(not(windows))]
        let _ = url;
    }
    pub fn mount(
        window: &Window,
        url: &Url,
        v: Viewport,
        token: u64,
        proxy: EventLoopProxy<Event>,
    ) -> Result<Self, String> {
        if !router::stays(url) {
            return Err("Outside DRM policy".into());
        }
        #[cfg(windows)]
        {
            let (screen, sound, opener) = (proxy.clone(), proxy.clone(), proxy.clone());
            // The first user keeps the folder that the component chooses by itself.
            use crate::browser::users;
            let own = (users::current() != users::FIRST)
                .then(|| users::folder(users::current()))
                .flatten()
                .map(|dir| dir.join("WebView2"));
            let mut place = wry::WebContext::new(own);
            let child = wry::WebViewBuilder::new_with_web_context(&mut place)
                .with_bounds(rect(v))
                .with_visible(false)
                .with_incognito(crate::browser::private::on())
                .with_new_window_req_handler(move |raw, _| {
                    if let Ok(url) = Url::parse(&raw)
                        && matches!(url.scheme(), "https" | "http")
                    {
                        let _ = opener.send_event(Event::NativeOpen(token, url));
                    }
                    wry::NewWindowResponse::Deny
                })
                .with_navigation_handler(move |raw| {
                    let Ok(url) = Url::parse(&raw) else {
                        return false;
                    };
                    let allowed = router::stays(&url);
                    // Never destroy a controller reentrantly inside its own callback.
                    // Reject off-list navigations before commit and transfer HTTP(S)
                    // to the event loop. Stale events cannot affect a later mount.
                    if matches!(url.scheme(), "https" | "http") {
                        let _ = proxy.send_event(Event::Native(token, url));
                    }
                    allowed
                })
                .with_url(url.as_str())
                .build_as_child(window)
                .map_err(|e| e.to_string())?;
            watch_fullscreen(&child, token, screen);
            watch_sound(&child, token, sound);
            Ok(Self {
                child,
                token,
                bounds: v,
                visible: false,
                quiet: None,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (window, v, token, proxy);
            Err("Unsupported platform".into())
        }
    }
    pub fn sync(&mut self, v: Viewport, visible: bool) {
        if self.bounds.x != v.x || self.bounds.y != v.y || self.bounds.size != v.size {
            #[cfg(windows)]
            if self.child.set_bounds(rect(v)).is_err() {
                let _ = self.child.set_visible(false);
                self.visible = false;
                return;
            }
            self.bounds = v;
        }
        if self.visible != visible {
            #[cfg(windows)]
            if self.child.set_visible(visible).is_err() {
                return;
            }
            self.visible = visible;
        }
    }
    pub fn exit_fullscreen(&self) {
        #[cfg(windows)]
        let _ = self
            .child
            .evaluate_script("document.fullscreenElement&&document.exitFullscreen()");
    }
    pub fn print(&self) {
        #[cfg(windows)]
        let _ = self.child.print();
    }
    pub fn history(&self, step: i8) {
        #[cfg(windows)]
        let _ = match step {
            -1 => self.child.go_back(),
            1 => self.child.go_forward(),
            _ => self.child.reload(),
        };
        #[cfg(not(windows))]
        let _ = step;
    }
}
