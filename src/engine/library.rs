//! Changes to bookmarks and history, and the choices of folders and programs that
//! need a dialog of Windows. Files are read on another thread.
use super::*;
use crate::browser::{bookmarks, storage::Bookmark};
use crate::ui::library::Change;

/// The result of something that did not happen on the window thread.
#[derive(Debug)]
pub enum Outcome {
    Bookmarks(Result<Vec<Bookmark>, String>),
    Folder(std::path::PathBuf),
    Cancelled,
}

impl ServoHost {
    fn aside(&mut self, work: impl FnOnce() -> Outcome + Send + 'static) {
        let proxy = self.delegate.waker.proxy.clone();
        let started = std::thread::Builder::new()
            .name("Files".into())
            .spawn(move || {
                let _ = proxy.send_event(Event::Library(work()));
            });
        if let Err(e) = started {
            self.chrome
                .settings
                .library
                .report(format!("無法開始：{e}"));
        }
    }
    pub(super) fn reload_bookmarks(&mut self) {
        match self.tabs.db.bookmarks() {
            Ok(list) => self.chrome.bookmarks = list,
            Err(e) => eprintln!("Bookmarks: {e}"),
        }
    }

    pub(super) fn change(&mut self, change: Change) {
        let db = &self.tabs.db;
        let mut notice = String::new();
        let done = match change {
            Change::Read(path) => {
                return self.aside(move || Outcome::Bookmarks(bookmarks::read(&path)));
            }
            Change::Pick => {
                let dialog = rfd::FileDialog::new()
                    .set_parent(&*self.window)
                    .add_filter("書籤", &["html", "htm", "json"])
                    .add_filter("所有檔案", &["*"]);
                return self.aside(move || match dialog.pick_file() {
                    Some(path) => Outcome::Bookmarks(bookmarks::read(&path)),
                    None => Outcome::Cancelled,
                });
            }
            Change::Add(b) => db.add_bookmarks(&[b]).map(drop),
            Change::Edit(old, new) => db.edit_bookmark(&old, &new),
            Change::Delete(url) => {
                notice.clone_from(&self.chrome.settings.library.notice);
                db.bookmark(&url, "", true)
            }
            Change::RenameFolder(old, new) => db.rename_folder(&old, &new),
            Change::DeleteFolder(name) => db.delete_folder(&name),
            Change::Forget(url) => db.forget_visits(&[url]),
            Change::ForgetFound(query) => db.history(&query, i64::MAX as usize).and_then(|found| {
                notice = format!("已刪除 {} 筆紀錄。", found.len());
                let urls: Vec<_> = found.into_iter().map(|visit| visit.url).collect();
                db.forget_visits(&urls)
            }),
            Change::ForgetRecent(seconds) => db.forget_recent(seconds).map(|count| {
                notice = format!("已刪除 {count} 筆紀錄。");
            }),
            Change::ForgetAll => {
                notice = "已刪除所有紀錄。".into();
                self.chrome.home.icons.clear();
                db.clear_history().map(drop)
            }
        };
        if let Err(e) = done {
            notice = format!("無法儲存：{e}");
        }
        self.chrome.history.clear();
        self.reload_bookmarks();
        self.chrome.settings.library.report(notice);
    }

    /// Continue when a file was read or a folder was chosen.
    pub(super) fn arrived(&mut self, outcome: Outcome) {
        let notice = match outcome {
            Outcome::Bookmarks(Ok(list)) => match self.tabs.db.add_bookmarks(&list) {
                Ok(0) => "沒有新的書籤，檔案中的書籤都已經有了。".into(),
                Ok(new) => format!("已匯入 {new} 個書籤。"),
                Err(e) => format!("無法儲存：{e}"),
            },
            Outcome::Bookmarks(Err(e)) => e,
            Outcome::Folder(path) => {
                self.set_download_folder(Some(path));
                String::new()
            }
            Outcome::Cancelled => String::new(),
        };
        self.reload_bookmarks();
        self.chrome.settings.library.report(notice);
        self.sync_viewport();
        self.sync_focus(self.window.has_focus());
        self.window.request_redraw();
    }

    fn set_download_folder(&mut self, path: Option<std::path::PathBuf>) {
        let text = path.as_ref().and_then(|path| path.to_str()).unwrap_or("");
        self.tabs.db.set_text_option("download_folder", text);
        self.tabs.downloads.folder = path;
    }

    /// Choose, open or reset the folder for downloads.
    pub(super) fn download_folder(&mut self, choice: usize) {
        let folder = self.tabs.downloads.place();
        match choice {
            0 => {
                let mut dialog = rfd::FileDialog::new().set_parent(&*self.window);
                if let Some(folder) = folder {
                    dialog = dialog.set_directory(folder);
                }
                self.aside(move || {
                    dialog
                        .pick_folder()
                        .map_or(Outcome::Cancelled, Outcome::Folder)
                });
            }
            1 => {
                if let Some(folder) = folder {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn();
                }
            }
            _ => self.set_download_folder(None),
        }
    }
}
