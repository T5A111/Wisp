//! Every page in a process that Windows lets reach almost nothing: no files of the user,
//! no network and no other programs. The rest of Wisp does those things for it.
//!
//! What pages and window tell each other beside Servo's own messages goes through here.
use servo_base::id::{ScriptEventLoopId, WebViewId};
use std::sync::Mutex;

/// To the pages.
#[cfg(windows)]
mod tag {
    pub const FONTS: u8 = 16;
    pub const SILENCE: u8 = 17;
    pub const INTERRUPT: u8 = 18;
    pub const DARK: u8 = 20;
    /// From a page.
    pub const SOUND: u8 = 19;
}

/// New pages have to know which tabs are silenced.
static SILENCED: Mutex<Vec<WebViewId>> = Mutex::new(vec![]);

/// Whether pages of this window run in processes of their own.
pub fn on() -> bool {
    #[cfg(windows)]
    return ipc_channel::sandbox::keeping();
    #[cfg(not(windows))]
    false
}

/// Whether they should, from the next start on. The user can turn it off.
pub fn wanted(db: &crate::browser::storage::Storage) -> bool {
    match std::env::var("WISP_SANDBOX") {
        Ok(value) => value != "0",
        // The desktop tests run in both ways.
        Err(_) => cfg!(windows) && db.option("isolate").map_or(!cfg!(test), |on| on == 1),
    }
}

fn tell(tag: u8, message: &impl serde::Serialize) {
    #[cfg(windows)]
    if on()
        && let Ok(text) = serde_json::to_vec(message)
    {
        ipc_channel::sandbox::tell(tag, &text);
    }
    #[cfg(not(windows))]
    let _ = (tag, message);
}

pub fn set_fonts(fonts: fonts::UserFonts) {
    tell(
        tag::FONTS,
        &(&fonts.text, &fonts.monospace, fonts.everywhere),
    );
    fonts::set_user_fonts(fonts);
}
/// Whether pages without a dark design are drawn in dark colors.
pub fn set_dark(on: bool) {
    pixels::dark::set(on);
    tell(tag::DARK, &on);
}
pub fn silence(view: WebViewId, on: bool) {
    let mut list = SILENCED.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|other| *other != view);
    if on {
        list.push(view);
    }
    drop(list);
    servo_media_player::sound::silence(view, on);
    tell(tag::SILENCE, &(view, on));
}
pub fn interrupt(id: ScriptEventLoopId) {
    script::interrupt_script(id);
    tell(tag::INTERRUPT, &id);
}

#[cfg(windows)]
fn program() -> std::io::Result<std::path::PathBuf> {
    // The test program cannot act as a page.
    #[cfg(test)]
    if let Some(program) = std::env::var_os("WISP_TEST_PROGRAM") {
        return Ok(program.into());
    }
    std::env::current_exe()
}

/// The list of the media plugins. It takes some seconds to make, so it is kept, and all
/// pages share it. They only read it: a page that could change it could reach the others.
/// Without it the first video would wait for it.
#[cfg(windows)]
pub fn list_plugins() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let Ok(program) = program() else { return };
    let plugins = program.with_file_name("gst-plugins");
    if !plugins.is_dir() {
        return;
    }
    let mut files: Vec<_> = plugins
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let about = file.metadata().ok()?;
            Some((file.path(), about.len(), about.modified().ok()?))
        })
        .collect();
    files.sort();
    let mut hash = DefaultHasher::new();
    files.hash(&mut hash);
    let Some(folder) = crate::browser::users::root()
        .or_else(|| program.parent().map(Into::into))
        .filter(|folder| std::fs::create_dir_all(folder).is_ok())
    else {
        return;
    };
    const PREFIX: &str = "media-plugins-";
    let name = format!("{PREFIX}{:016x}.bin", hash.finish());
    let list = folder.join(&name);
    // SAFETY: Windows-only. Pages inherit these.
    unsafe {
        std::env::set_var("GST_REGISTRY_1_0", &list);
        std::env::set_var("GST_REGISTRY_UPDATE", "no");
    }
    if list.exists() {
        return;
    }
    std::thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        // Several windows may start at the same time.
        let new = folder.join(format!("{PREFIX}{}.new", std::process::id()));
        let made = std::process::Command::new(program)
            .arg("--list-plugins")
            .env("GST_REGISTRY_1_0", &new)
            .env("GST_REGISTRY_UPDATE", "yes")
            .env("GST_REGISTRY_FORK", "no")
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
        if made.is_ok_and(|status| status.success())
            && ipc_channel::sandbox::allow(&new).is_ok()
            && std::fs::rename(&new, &list).is_ok()
        {
            // Those of other versions, and of programs that ended too early.
            let old = |file: &std::fs::DirEntry| {
                let time = file.metadata().and_then(|about| about.modified()).ok()?;
                Some(time.elapsed().ok()?.as_secs() > 600)
            };
            let files = folder.read_dir().into_iter().flatten().flatten();
            for file in files.filter(|file| {
                let other = file.file_name();
                let other = other.to_string_lossy();
                other.starts_with(PREFIX) && *other != *name && old(file) == Some(true)
            }) {
                let _ = std::fs::remove_file(file.path());
            }
        }
        let _ = std::fs::remove_file(new);
    });
}

/// Before Servo starts. `sound` hears which pages can be heard.
#[cfg(windows)]
pub fn prepare(
    sound: impl Fn(WebViewId, bool) + Send + Sync + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    use ipc_channel::sandbox;
    let program = program()?;
    // Pages may read the program and its libraries, and nothing next to them.
    let folder = program.parent().ok_or("Missing program folder")?;
    let plugins = folder.join("gst-plugins");
    let mut files = vec![program.clone(), plugins.clone()];
    for folder in [folder, &plugins] {
        let entries = folder.read_dir().into_iter().flatten().flatten();
        files.extend(
            entries
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|e| e == "dll")),
        );
    }
    for file in files.iter().filter(|file| file.exists()) {
        sandbox::allow(file).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    list_plugins();
    sandbox::listen(move |tag, data| {
        if tag == tag::SOUND
            && let Ok((view, on)) = serde_json::from_slice(data)
        {
            sound(view, on);
        }
    });
    sandbox::greet(|| {
        let fonts = fonts::user_fonts();
        let fonts = serde_json::to_vec(&(fonts.text, fonts.monospace, fonts.everywhere));
        let list = SILENCED.lock().unwrap_or_else(|e| e.into_inner());
        let silenced = list.iter().map(|view| serde_json::to_vec(&(view, true)));
        let dark = serde_json::to_vec(&pixels::dark::on());
        [(tag::FONTS, fonts), (tag::DARK, dark)]
            .into_iter()
            .chain(silenced.map(|text| (tag::SILENCE, text)))
            .filter_map(|(tag, text)| Some((tag, text.ok()?)))
            .collect()
    });
    sandbox::keep(program);
    Ok(())
}

/// This process is a page. Returns when the page is closed.
#[cfg(windows)]
pub fn run(token: &str) {
    use ipc_channel::sandbox;
    // SAFETY: No other thread runs yet. A page cannot start the plugin scanner.
    unsafe {
        std::env::set_var("GST_REGISTRY_FORK", "no");
        if let Ok(program) = std::env::current_exe() {
            let plugins = program.with_file_name("gst-plugins");
            std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", plugins);
        }
    }
    sandbox::listen(|tag, data| match tag {
        tag::FONTS => {
            if let Ok((text, monospace, everywhere)) = serde_json::from_slice(data) {
                fonts::set_user_fonts(fonts::UserFonts {
                    text,
                    monospace,
                    everywhere,
                });
            }
        }
        tag::DARK => {
            if let Ok(on) = serde_json::from_slice(data) {
                pixels::dark::set(on);
            }
        }
        tag::SILENCE => {
            if let Ok((view, on)) = serde_json::from_slice(data) {
                servo_media_player::sound::silence(view, on);
            }
        }
        tag::INTERRUPT => {
            if let Ok(id) = serde_json::from_slice(data) {
                // The message that the script must look for comes another way, and may be
                // later than this. A script that finds none goes on.
                std::thread::spawn(move || {
                    for wait in [0, 10, 50, 200, 1000, 3000] {
                        std::thread::sleep(std::time::Duration::from_millis(wait));
                        script::interrupt_script(id);
                    }
                });
            }
        }
        _ => {}
    });
    servo_media_player::sound::set_sink(Box::new(|view, on| {
        if let Ok(text) = serde_json::to_vec(&(view, on)) {
            sandbox::report(tag::SOUND, &text);
        }
    }));
    match sandbox::enter(token) {
        Some(token) => libservo::run_content_process(token),
        None => eprintln!("Wisp starts this by itself."),
    }
}
