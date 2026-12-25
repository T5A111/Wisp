//! Users and backups. Dialogs, encryption and files are handled on other threads, so
//! that pages and videos continue meanwhile.
use super::*;
use crate::browser::{
    backup::{self, Data, Outcome},
    storage::Storage,
    sync::{self, Report},
    users,
};
use crate::ui::layout::Layout;
use std::sync::Arc;

fn file_name(path: &std::path::Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn read(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let failed = |e| format!("無法讀取檔案：{e}");
    if std::fs::metadata(path).map_err(failed)?.len() > backup::LIMIT {
        return Err("這不是 Wisp 的備份檔".into());
    }
    let content = std::fs::read(path).map_err(failed)?;
    if backup::recognized(&content) {
        Ok(content)
    } else {
        Err("這不是 Wisp 的備份檔".into())
    }
}

/// Create a user from a backup, completely or not at all.
fn create(data: &Data) -> Result<(String, usize), String> {
    let name = users::free_name(&data.name);
    let user = users::create(&name, data.color).map_err(|e| format!("無法新增使用者：{e}"))?;
    let fill = || {
        let folder = users::folder(&user.id).ok_or("找不到使用者的資料夾")?;
        let db = Storage::at(&folder).map_err(|e| format!("無法建立資料：{e}"))?;
        std::fs::write(
            folder.join(Layout::FILE),
            Layout::parse(&data.appearance).text(),
        )
        .map_err(|e| format!("無法寫入設定：{e}"))?;
        backup::restore(data, &db, &user.id, true)
    };
    match fill() {
        Ok(missing) => Ok((name, missing)),
        Err(e) => {
            let _ = users::remove(&user.id);
            Err(e)
        }
    }
}

fn remark(missing: usize) -> String {
    if missing == 0 {
        String::new()
    } else {
        format!("有 {missing} 組密碼無法儲存。")
    }
}

impl ServoHost {
    fn background(&mut self, work: impl FnOnce() -> Outcome + Send + 'static) {
        let proxy = self.delegate.waker.proxy.clone();
        let started = std::thread::Builder::new()
            .name("Backup".into())
            .spawn(move || {
                let _ = proxy.send_event(Event::Backup(work()));
            });
        if let Err(e) = started {
            self.report(false, format!("無法開始：{e}"));
        }
    }
    fn report(&mut self, done: bool, notice: String) {
        let ctx = self.chrome.gui.egui_ctx.clone();
        self.chrome.settings.report(&ctx, done, notice);
    }

    pub(super) fn manage(&mut self, action: Action) {
        // A private window reads the settings of its user and changes nothing.
        if crate::browser::private::on() && !matches!(action, Action::OpenUser(_)) {
            return;
        }
        match action {
            Action::ManageUsers => {
                self.open_settings();
                let ctx = self.chrome.gui.egui_ctx.clone();
                self.chrome.settings.open(0, &ctx);
            }
            Action::OpenUser(id) => {
                self.chrome.blur();
                if (id != users::current() || crate::browser::private::on())
                    && let Err(e) = users::open(&id)
                {
                    self.chrome.note = Some((Instant::now(), format!("無法開啟：{e}")));
                }
            }
            Action::SaveUser(id, name, color) => {
                let done = match &id {
                    Some(id) => users::change(id, &name, color),
                    None => users::create(&name, color).map(drop),
                };
                match done {
                    Ok(()) => {
                        let text = if id.is_none() {
                            format!("已新增「{name}」，按「開啟」即可使用。")
                        } else {
                            String::new()
                        };
                        self.report(true, text);
                        self.window.set_title(&users::title("設定"));
                    }
                    Err(e) => self.report(false, e.to_string()),
                }
            }
            Action::RemoveUser(id) => match users::remove(&id) {
                Ok(()) => self.report(true, "已刪除使用者。".into()),
                Err(e) => self.report(false, e.to_string()),
            },
            Action::Export {
                password,
                passwords,
                history,
            } => {
                let look = self.chrome.layout.text();
                let data = match backup::collect(&self.tabs.db, look, history, passwords) {
                    Ok(data) => data,
                    Err(e) => return self.report(false, e),
                };
                let dialog = rfd::FileDialog::new()
                    .set_parent(&*self.window)
                    .add_filter("Wisp 備份", &[backup::EXTENSION])
                    .set_file_name(format!("Wisp 備份.{}", backup::EXTENSION));
                self.background(move || {
                    let Some(path) = dialog.save_file() else {
                        return Outcome::Cancelled;
                    };
                    match backup::seal(&data, &password) {
                        Ok(content) => match backup::write(&path, &content) {
                            Ok(()) => Outcome::Saved(file_name(&path)),
                            Err(e) => Outcome::Failed(format!("無法寫入檔案：{e}")),
                        },
                        Err(e) => Outcome::Failed(e.into()),
                    }
                });
            }
            Action::PickBackup => {
                let dialog = rfd::FileDialog::new()
                    .set_parent(&*self.window)
                    .add_filter("Wisp 備份", &[backup::EXTENSION])
                    .add_filter("所有檔案", &["*"]);
                self.background(move || {
                    let Some(path) = dialog.pick_file() else {
                        return Outcome::Cancelled;
                    };
                    match read(&path) {
                        Ok(content) => Outcome::Chosen(file_name(&path), Arc::new(content)),
                        Err(e) => Outcome::Failed(e),
                    }
                });
            }
            Action::PickSync => {
                let mut dialog = rfd::FileDialog::new()
                    .set_parent(&*self.window)
                    .set_title("選擇雲端硬碟的資料夾");
                if let Some(place) = sync::likely() {
                    dialog = dialog.set_directory(place);
                }
                let own = sync::own_file(&self.tabs.db);
                let proxy = self.delegate.waker.proxy.clone();
                let started = std::thread::Builder::new()
                    .name("Folder".into())
                    .spawn(move || {
                        let report = match dialog.pick_folder() {
                            Some(chosen) => {
                                let folder = sync::place(&chosen);
                                let used = sync::in_use(&folder, &own);
                                Report::Folder(folder, used)
                            }
                            None => Report::Cancelled,
                        };
                        let _ = proxy.send_event(Event::Sync(report));
                    });
                if let Err(e) = started {
                    self.report(false, format!("無法開始：{e}"));
                }
            }
            Action::Sync(command) => self.sync.tell(command),
            Action::Import(content, password, new) => {
                self.background(move || match backup::open(&content, &password) {
                    Ok(data) => Outcome::Read(Box::new(data), new),
                    Err(e) => Outcome::Failed(e.into()),
                });
            }
            _ => {}
        }
    }

    pub(super) fn synced(&mut self, report: Report) {
        match report {
            Report::Folder(folder, used) => self.chrome.settings.synced_folder(folder, used),
            Report::Cancelled => self.report(false, String::new()),
            Report::Asked(status, done) => {
                self.chrome.settings.sync = status;
                let ctx = self.chrome.gui.egui_ctx.clone();
                self.chrome.settings.synced(&ctx, done);
            }
            Report::Changed(status, look) => {
                self.chrome.settings.sync = status;
                // The width of the sidebar belongs to this screen.
                let look = look.map(|look| Layout {
                    width: self.chrome.layout.width,
                    ..Layout::parse(&look)
                });
                self.adopt(look.map(Layout::text).as_deref());
                self.chrome.settings.library.refresh();
            }
            Report::Status(status) => {
                self.chrome.settings.sync = status;
                // Only the settings show it.
                if !self.tabs.current().settings {
                    return;
                }
            }
        }
        self.sync_viewport();
        self.sync_focus(self.window.has_focus());
        self.window.request_redraw();
    }

    /// Continue when a background step has ended.
    pub(super) fn backup(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Saved(name) => self.report(true, format!("已匯出「{name}」。")),
            Outcome::Chosen(name, content) => self.chrome.settings.chosen(name, content),
            Outcome::Cancelled => self.report(false, String::new()),
            Outcome::Failed(e) => self.report(false, e),
            Outcome::Read(data, true) => match create(&data) {
                Ok((name, missing)) => {
                    let text = format!("已還原成新使用者「{name}」。{}", remark(missing));
                    self.report(true, text);
                }
                Err(e) => self.report(false, e),
            },
            Outcome::Read(data, false) => {
                match backup::restore(&data, &self.tabs.db, users::current(), false) {
                    Ok(missing) => {
                        let look = Some(data.appearance.as_str()).filter(|a| !a.is_empty());
                        self.adopt(look);
                        let text = format!("已還原到目前的使用者。{}", remark(missing));
                        self.report(true, text);
                    }
                    Err(e) => self.report(false, e),
                }
            }
        }
        self.sync_viewport();
        self.sync_focus(self.window.has_focus());
        self.window.request_redraw();
    }

    /// Use restored or synchronized data in the running window.
    fn adopt(&mut self, look: Option<&str>) {
        if let Some(look) = look {
            self.chrome.layout = Layout::parse(look);
            // Now, because a hidden window does not draw.
            self.chrome.layout.save();
        }
        self.reload_bookmarks();
        let db = &self.tabs.db;
        self.chrome.engine = db.option("engine").unwrap_or(0).min(2) as usize;
        self.chrome.history = db.list(true).unwrap_or_default();
        let color = self.chrome.layout.color_icons;
        if let Err(e) = self.chrome.home.load(&self.chrome.gui.egui_ctx, db, color) {
            eprintln!("Shortcuts: {e}");
        }
        crate::engine::sandbox::set_fonts(db.fonts());
        self.tabs.drm.set(db.option("drm").unwrap_or(1) != 0);
        let filter = &self.tabs.filter;
        let block = db.option("block").unwrap_or(1) != 0;
        filter.enabled.set(filter.easylist.get() && block);
        filter.set_sites(&db.text_option("allow-ads").unwrap_or_default());
        self.tabs.permissions.reload(db);
        self.dark.load(db);
        let delay = db.option("delay").unwrap_or(300).clamp(1, 86400);
        self.tabs.set_delay(delay);
        self.sync_grants();
    }
}
