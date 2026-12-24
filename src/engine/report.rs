//! A page that does not work: what the user sees and what went wrong in it, kept in a
//! folder on this computer. Nothing is sent.
use super::delegate::Event;
use libservo::{JSValue, WebView, WebViewId};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use url::Url;

const MOST: usize = 40;
/// Pages that sleep or close do not all say so.
const PAGES: usize = 64;

/// What went wrong in the open pages since each began to load.
#[derive(Default)]
pub struct Troubles(RefCell<VecDeque<(WebViewId, Vec<String>)>>);

impl Troubles {
    pub fn add(&self, page: WebViewId, text: &str) {
        let mut pages = self.0.borrow_mut();
        let at = pages.iter().position(|(id, _)| *id == page);
        let at = at.unwrap_or_else(|| {
            pages.truncate(PAGES - 1);
            pages.push_front((page, vec![]));
            0
        });
        let list = &mut pages[at].1;
        if list.len() < MOST {
            // Some pages print whole files.
            let line: String = text.chars().take(400).collect();
            let line = line.replace(['\r', '\n'], " ");
            if !list.contains(&line) {
                list.push(line);
            }
        }
    }
    pub fn forget(&self, page: WebViewId) {
        self.0.borrow_mut().retain(|(id, _)| *id != page);
    }
    pub fn list(&self, page: WebViewId) -> Vec<String> {
        let pages = self.0.borrow();
        let found = pages.iter().find(|(id, _)| *id == page);
        found.map(|(_, list)| list.clone()).unwrap_or_default()
    }
}

/// Of the current user.
pub fn folder() -> Option<PathBuf> {
    use crate::browser::users;
    Some(users::folder(users::current())?.join("Reports"))
}

const ASK: &str = r"(() => {
    const images = [...document.images].filter(i => i.complete && !i.naturalWidth && i.currentSrc);
    return [
        'state: ' + document.readyState,
        'window: ' + innerWidth + ' x ' + innerHeight + ' @ ' + devicePixelRatio,
        'scroll: ' + Math.round(scrollX) + ', ' + Math.round(scrollY),
        'mode: ' + document.compatMode + ', ' + document.characterSet,
        'elements: ' + document.getElementsByTagName('*').length,
        ...images.slice(0, 10).map(i => 'image without picture: ' + i.currentSrc.slice(0, 200)),
    ].join('\n');
})()";

/// Keep a report. The answer is an `Event::Reported`.
pub fn save(
    view: &WebView,
    picture: Option<image::RgbaImage>,
    troubles: Vec<String>,
    settings: String,
    proxy: winit::event_loop::EventLoopProxy<Event>,
) {
    let (send, answer) = std::sync::mpsc::channel();
    view.evaluate_javascript(ASK, move |result| {
        if let Ok(JSValue::String(text)) = result {
            let _ = send.send(text);
        }
    });
    let url = view.url();
    let title = view.page_title().unwrap_or_default();
    std::thread::spawn(move || {
        // A page that hangs never answers.
        let page = answer
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap_or_else(|_| "The page does not answer.".into());
        let result = folder()
            .ok_or_else(|| std::io::Error::other("找不到使用者資料夾"))
            .and_then(|folder| {
                let text = describe(url.as_ref(), &title, &page, &troubles, &settings);
                write(&folder, url.as_ref(), &text, picture)
            });
        let _ = proxy.send_event(Event::Reported(result.map_err(|e| e.to_string())));
    });
}

fn describe(
    url: Option<&Url>,
    title: &str,
    page: &str,
    troubles: &[String],
    settings: &str,
) -> String {
    let url = url.map_or_else(String::new, |url| {
        let mut url = url.clone();
        // Refused only by addresses that have none.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.into()
    });
    let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let version = crate::browser::install::version();
    let troubles = if troubles.is_empty() {
        "-".into()
    } else {
        troubles.join("\n")
    };
    format!(
        "Wisp 網站問題回報。只存在這台電腦，沒有傳送。\n\
         網址、錯誤與圖片可能含有個人資料，交給別人前請先看過。\n\n\
         發生了什麼（可自行填寫）：\n\n\n\
         url: {url}\ntitle: {title}\ntime: {time}\nversion: {version}\n{settings}\n\n\
         {page}\n\n--- errors, warnings and blocked requests ---\n{troubles}\n"
    )
}

fn write(
    folder: &Path,
    url: Option<&Url>,
    text: &str,
    picture: Option<image::RgbaImage>,
) -> std::io::Result<PathBuf> {
    let host = url.and_then(Url::host_str).unwrap_or("page");
    // An address of IPv6 has characters that Windows refuses.
    let host: String = host
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let name = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    std::fs::create_dir_all(folder)?;
    let mut place = folder.join(format!("{name} {host}"));
    let mut number = 1;
    while let Err(error) = std::fs::create_dir(&place) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        number += 1;
        place = folder.join(format!("{name} {host} {number}"));
    }
    std::fs::write(place.join("report.txt"), text)?;
    if let Some(picture) = picture {
        let picture = image::DynamicImage::ImageRgba8(picture).into_rgb8();
        picture
            .save(place.join("page.png"))
            .map_err(std::io::Error::other)?;
    }
    Ok(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_kept_apart() {
        let folder = tempfile::tempdir().unwrap();
        let url = Url::parse("https://me:secret@[::1]:8080/a?b=c").unwrap();
        let text = describe(Some(&url), "Title", "state: x", &["bad".into()], "ads: on");
        assert!(text.contains("url: https://[::1]:8080/a?b=c\ntitle: Title"));
        assert!(!text.contains("secret") && text.ends_with("---\nbad\n"));
        let picture = || Some(image::RgbaImage::new(3, 2));
        let first = write(folder.path(), Some(&url), &text, picture()).unwrap();
        let second = write(folder.path(), Some(&url), &text, None).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_to_string(first.join("report.txt")).unwrap(),
            text
        );
        assert!(first.join("page.png").exists() && !second.join("page.png").exists());
    }

    #[test]
    fn troubles_stay_small() {
        let troubles = Troubles::default();
        let page = servo_base::id::TEST_WEBVIEW_ID;
        for _ in 0..2 {
            for i in 0..100 {
                troubles.add(page, &format!("{i}\n{}", "長".repeat(1000)));
            }
        }
        let list = troubles.list(page);
        assert_eq!(list.len(), MOST);
        assert!(
            list.iter()
                .all(|line| line.chars().count() <= 400 && !line.contains('\n'))
        );
        troubles.forget(page);
        assert!(troubles.list(page).is_empty());
    }
}
