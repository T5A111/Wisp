#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

mod browser;
mod engine;
mod ui;

// SAFETY: This executable defines the GPU driver exports exactly once. Only
// surfman initializes their values, on the event thread before creating GL.
#[cfg(target_os = "windows")]
surfman::declare_surfman!();

use std::error::Error;

use engine::delegate::{Event, Waker};
use engine::servo_host::ServoHost;
use url::Url;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

struct App {
    url: Url,
    waker: Waker,
    host: Option<ServoHost>,
    error: Option<Box<dyn Error>>,
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.host.is_none() {
            match ServoHost::new(events, self.waker.clone(), self.url.clone()) {
                Ok(host) => self.host = Some(host),
                Err(error) => {
                    self.error = Some(error);
                    events.exit();
                }
            }
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Repaint(when) => {
                if let Some(host) = &mut self.host {
                    host.schedule(when);
                }
            }
            Event::Wake => {
                self.waker.acknowledge();
                if let Some(host) = &mut self.host {
                    #[cfg(test)]
                    {
                        host.wake_pumps += 1;
                    }
                    host.pump();
                    host.paint_covered();
                }
            }
            Event::Disconnected => {
                self.error = Some("Servo backend disconnected".into());
                events.exit();
            }
            other => {
                if let Some(host) = &mut self.host
                    && host.tab_event(other)
                {
                    events.exit();
                }
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(host) = self.host.as_mut().filter(|host| host.id() == id) else {
            return;
        };
        if host.handle(&event) {
            events.exit();
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some(host) = &mut self.host {
            host.drop_files();
            events.set_control_flow(host.wait());
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.host = None;
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(windows)]
    if let Some(dir) = std::env::current_exe()?.parent() {
        let plugins = dir.join("gst-plugins");
        let scanner = dir.join("gst-plugin-scanner.exe");
        if plugins.is_dir() && scanner.is_file() {
            // SAFETY: Windows-only, before Servo/GStreamer or worker threads
            // start. Both paths belong to this executable's runtime directory.
            unsafe {
                std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", plugins);
                std::env::set_var("GST_PLUGIN_SCANNER_1_0", scanner);
            }
        }
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if let [mode, token] = &args[..]
        && mode == "--content-process"
    {
        engine::sandbox::run(token);
        return Ok(());
    }
    #[cfg(windows)]
    if args == ["--list-plugins"] {
        return gstreamer::init().map_err(Into::into);
    }
    #[cfg(all(windows, not(test)))]
    {
        if args == ["--erase-data"] {
            return browser::users::erase_everything().map_err(Into::into);
        }
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn SetCurrentProcessExplicitAppUserModelID(name: *const u16) -> i32;
        }
        // The task bar joins the window with the shortcut of the same name.
        let name: Vec<u16> = "Wisp.Browser\0".encode_utf16().collect();
        // SAFETY: The text is terminated.
        unsafe {
            SetCurrentProcessExplicitAppUserModelID(name.as_ptr());
        }
    }
    browser::private::sweep();
    let wanted = args.iter().position(|arg| arg == "--private");
    let private = wanted.map(|at| {
        args.remove(at);
        browser::private::enter()
    });
    let wanted = args.iter().position(|arg| arg.starts_with("--user="));
    let wanted = wanted.map(|at| args.remove(at));
    browser::users::enter(
        wanted
            .as_deref()
            .and_then(|arg| arg.strip_prefix("--user=")),
    );
    #[cfg(not(test))]
    if private.is_none() {
        use browser::users::{Claim, claim};
        let link = args.first().and_then(|arg| Url::parse(arg).ok());
        match claim(link.as_ref())? {
            Claim::Ready => {}
            Claim::Shown => return Ok(()),
            Claim::Busy => {
                #[cfg(windows)]
                rfd::MessageDialog::new()
                    .set_title("Wisp")
                    .set_description(
                        "這位使用者的 Wisp 仍在執行或正在結束。請關閉它的視窗，或稍後再試。",
                    )
                    .show();
                return Ok(());
            }
        }
    }
    let url = Url::parse(args.first().map_or("wisp:home", String::as_str))?;
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| "Could not set TLS provider")?;
    let events = EventLoop::<Event>::with_user_event().build()?;
    events.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        url,
        waker: Waker::new(events.create_proxy()),
        host: None,
        error: None,
    };
    events.run_app(&mut app)?;
    if let Some(lock) = private {
        browser::private::leave(lock);
    }
    let error = app.error.take();
    drop(app);
    #[cfg(windows)]
    engine::pdf::leave(error.as_deref());
    error.map_or(Ok(()), Err)
}
