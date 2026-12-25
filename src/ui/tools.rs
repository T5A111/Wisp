use super::{chrome_overlay::Action, glass::Palette, icons::Icon};
use crate::browser::tab_manager::Tabs;
use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use url::Url;

#[derive(Default)]
pub(crate) struct SitePanel {
    pub sites: Vec<libservo::SiteData>,
    confirm: Option<Option<String>>,
    search: String,
}

impl SitePanel {
    pub(super) fn show(&mut self, list: &mut Ui) -> Option<Action> {
        use libservo::StorageType;
        list.label("清除 Cookie、本機儲存、快取與網站權限。已儲存的密碼會保留。");
        list.label("不含 DRM 分頁、書籤與瀏覽紀錄。");
        list.add_space(12.);
        let mut action = None;
        if let Some(target) = self.confirm.clone() {
            let label = target.as_deref().unwrap_or("所有網站");
            list.label(format!("確定清除「{label}」的資料？"));
            list.label("這可能會讓你登出。已開啟的頁面可能再次寫入資料。");
            list.horizontal(|ui| {
                if ui.button("取消").clicked() {
                    self.confirm = None;
                }
                if ui.button("確定清除").clicked() {
                    action = Some(Action::RemoveData(target));
                }
            });
            return action;
        }
        list.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("搜尋網站")
                    .desired_width(215.),
            );
            if ui.button("重新整理").clicked() {
                action = Some(Action::SiteData);
            }
            if ui
                .add_enabled(!self.sites.is_empty(), egui::Button::new("清除所有網站…"))
                .clicked()
            {
                self.confirm = Some(None);
            }
        });
        let query = self.search.trim().to_lowercase();
        list.add_space(8.);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(list, |ui| {
                for site in &self.sites {
                    let name = site.name();
                    if !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    let types = site.storage_types();
                    let labels = [
                        (StorageType::Cookies, "Cookie"),
                        (StorageType::Local, "本機"),
                        (StorageType::Session, "工作階段"),
                    ]
                    .into_iter()
                    .filter_map(|(flag, label)| types.contains(flag).then_some(label))
                    .collect::<Vec<_>>()
                    .join(" · ");
                    entry(ui, &name, &labels, "清除…", || {
                        self.confirm = Some(Some(name.clone()));
                    });
                }
            });
        action
    }
}

/// One item of a list, with a button at its end.
pub(super) fn entry(ui: &mut Ui, name: &str, note: &str, button: &str, press: impl FnOnce()) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(button).clicked() {
                press();
            }
            ui.weak(note);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate())
                    .on_hover_text(name);
            });
        });
    });
}

/// Choose the fonts web pages are shown in.
#[derive(Default)]
pub(crate) struct FontPanel {
    families: Vec<String>,
    search: String,
}

impl FontPanel {
    pub(super) fn show(&mut self, list: &mut Ui, monospace: bool) -> Option<Action> {
        if self.families.is_empty() {
            self.families = fonts::installed_families();
        }
        let current = fonts::user_fonts();
        let mut action = None;
        let shown = |name: &str| {
            if name.is_empty() {
                "自動".to_owned()
            } else {
                name.to_owned()
            }
        };
        list.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("搜尋已安裝的字型")
                    .desired_width(215.),
            );
        });
        list.label("已開啟的頁面重新整理後套用。");
        list.add_space(8.);
        let query = self.search.trim().to_lowercase();
        let selected = if monospace {
            &current.monospace
        } else {
            &current.text
        };
        let automatic = String::new();
        let rows: Vec<&String> = std::iter::once(&automatic)
            .chain(&self.families)
            .filter(|name| name.to_lowercase().contains(&query))
            .collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(list, 30., rows.len(), |ui, range| {
                for name in &rows[range] {
                    let row = egui::Button::selectable(*name == selected, shown(name));
                    if ui
                        .add_sized([ui.available_width(), 30.], row.right_text(""))
                        .clicked()
                    {
                        let mut fonts = current.clone();
                        if monospace {
                            fonts.monospace = (*name).clone();
                        } else {
                            fonts.text = (*name).clone();
                        }
                        action = Some(Action::SetFonts(fonts));
                    }
                }
            });
        action
    }
}

pub(super) fn permissions(list: &mut Ui, tabs: &Tabs) -> Option<Action> {
    list.label("移除後，網站下次需要時會重新詢問。已開啟的頁面請重新整理。");
    list.add_space(10.);
    let rows = tabs.permissions.list();
    if rows.is_empty() {
        list.label("目前沒有記住任何網站的選擇。");
    }
    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(list, |ui| {
            for (site, feature, allow) in rows {
                let state = match (allow, feature) {
                    (_, crate::browser::permissions::Feature::Passwords) => "不再",
                    (true, _) => "已允許",
                    _ => "已封鎖",
                };
                let note = format!("{state}{}", feature.label());
                entry(ui, &site, &note, "移除", || {
                    action = Some(Action::Forget(site.clone(), feature));
                });
            }
        });
    action
}

pub(super) fn downloads(ui: &mut Ui, pal: &Palette, tabs: &Tabs, exiting: bool) -> Option<Action> {
    use crate::browser::downloads::State;
    let Some(mut list) = pal.sheet(ui, vec2(560., 440.), "下載管理") else {
        return Some(Action::Dismiss);
    };
    if exiting {
        let count = tabs.downloads.active_count();
        list.label(if count == 0 {
            "下載工作已結束，可以關閉 Wisp。".to_owned()
        } else {
            format!("還有 {count} 筆下載工作。關閉 Wisp 會中斷未完成的下載。")
        });
        let mut choice = None;
        list.horizontal(|ui| {
            if ui.button("留在 Wisp").clicked() {
                choice = Some(Action::Dismiss);
            }
            if ui
                .button(if count > 0 {
                    "中斷下載並關閉"
                } else {
                    "關閉 Wisp"
                })
                .clicked()
            {
                choice = Some(Action::ExitNow);
            }
        });
        if choice.is_some() {
            return choice;
        }
        list.separator();
    }
    let folder = tabs.downloads.place().unwrap_or_default();
    let text = format!("本次工作階段　·　儲存到　{}", folder.display());
    list.add(egui::Label::new(text).truncate());
    if let Some(message) = &tabs.downloads.notice {
        list.label(message);
    }
    if tabs.downloads.jobs.is_empty() {
        list.add_space(24.);
        list.label("尚無下載。");
    }
    let mut action = None;
    egui::ScrollArea::vertical().show(&mut list, |ui| {
        for job in tabs.downloads.jobs.iter().rev() {
            ui.separator();
            ui.add(egui::Label::new(egui::RichText::new(&job.name).strong()).truncate())
                .on_hover_text(&job.name);
            ui.label(egui::RichText::new(format!("來源　{}", job.source)).size(12.));
            match job.state() {
                State::Asking => {
                    ui.horizontal(|ui| {
                        ui.label("這個網頁想連續下載多個檔案");
                        if ui.button("全部允許").clicked() {
                            action = Some(Action::AllowDownloads);
                        }
                        if ui.button("取消").clicked() {
                            job.cancel();
                        }
                    });
                }
                State::Queued => {
                    ui.horizontal(|ui| {
                        ui.label("等待中");
                        if ui.button("取消").clicked() {
                            job.cancel();
                        }
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
                State::Running(bytes, total) => {
                    ui.horizontal(|ui| {
                        ui.label(format!("{:.2} MiB", bytes as f64 / 1048576.));
                        if let Some(size) = total.filter(|n| *n > 0) {
                            ui.add(
                                egui::ProgressBar::new(bytes as f32 / size as f32)
                                    .desired_width(155.)
                                    .show_percentage(),
                            );
                        }
                        if ui.button("暫停").clicked() {
                            job.pause();
                        }
                        if ui.button("取消").clicked() {
                            job.cancel();
                        }
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
                State::Paused(bytes, total, reason) => {
                    ui.horizontal(|ui| {
                        let mib = |n: u64| n as f64 / 1048576.;
                        ui.label(match total.filter(|n| *n > 0) {
                            Some(size) => {
                                format!("已暫停　{:.2} / {:.2} MiB", mib(bytes), mib(size))
                            }
                            None => format!("已暫停　{:.2} MiB", mib(bytes)),
                        });
                        if ui.button("繼續").clicked() {
                            job.resume();
                        }
                        if ui.button("取消").clicked() {
                            job.cancel();
                        }
                    });
                    if let Some(reason) = reason {
                        ui.label(egui::RichText::new(reason).size(12.));
                    }
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(500));
                }
                State::Saving => {
                    ui.label("正在儲存…");
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
                State::Done(path) => {
                    ui.label(format!("已完成　{}", path.display()));
                    ui.horizontal(|ui| {
                        #[cfg(windows)]
                        if ui.button("在資料夾中顯示").clicked() {
                            use std::os::windows::process::CommandExt;
                            // The name was sanitized and cannot contain a quote.
                            let _ = std::process::Command::new("explorer.exe")
                                .raw_arg(format!("/select,\"{}\"", path.display()))
                                .spawn();
                        }
                        if ui.button("複製路徑").clicked() {
                            ui.ctx().copy_text(path.to_string_lossy().into_owned());
                        }
                    });
                }
                State::Failed(reason) => {
                    ui.label(format!("下載失敗　{reason}"));
                }
                State::Cancelled => {
                    ui.label("已取消");
                }
            }
        }
    });
    action
}

pub(super) fn suggestions(
    tabs: &Tabs,
    bookmarks: &[crate::browser::storage::Bookmark],
    history: &[(Url, String)],
    query: &str,
) -> Vec<(String, Action)> {
    let q = query.trim().to_lowercase();
    let matches =
        |u: &Url, t: &str| t.to_lowercase().contains(&q) || u.as_str().to_lowercase().contains(&q);
    let mut results = vec![];
    let mut seen = std::collections::HashSet::new();
    for t in &tabs.items {
        if t.id != tabs.active && !t.home && matches(&t.url, &t.title) && seen.insert(&t.url) {
            results.push((format!("切換分頁　{}", t.title), Action::Select(t.id)));
            if results.len() == 2 {
                break;
            }
        }
    }
    type Pages<'a> = Box<dyn Iterator<Item = (&'a Url, &'a String)> + 'a>;
    let marks: Pages = Box::new(bookmarks.iter().map(|b| (&b.url, &b.title)));
    let visits: Pages = Box::new(history.iter().map(|(url, title)| (url, title)));
    for (label, list) in [("書籤", marks), ("歷史", visits)] {
        let mut n = 0;
        for (u, title) in list {
            if matches(u, title) && seen.insert(u) {
                results.push((
                    format!("{label}　{title}　·　{}", u.host_str().unwrap_or("")),
                    Action::Go(u.clone()),
                ));
                n += 1;
                if n == 2 {
                    break;
                }
            }
        }
    }
    results
}

#[derive(Default)]
pub struct Find {
    pub query: String,
    pub result: String,
    pub sequence: u64,
    pub index: i32,
    pub focus: bool,
}
impl Find {
    pub(super) fn panel(&mut self, ui: &mut Ui, pal: &Palette, page: Rect) -> Option<Action> {
        let r = Rect::from_min_size(
            pos2((page.right() - 393.).max(8.), page.top() + 8.),
            vec2(382., 50.),
        );
        pal.pane(ui.painter(), r, 12, pal.panel);
        if ui.input(|i| {
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pt| !r.contains(pt))
        }) {
            return Some(Action::Dismiss);
        }
        let edit = ui.place(
            Rect::from_min_size(r.min + vec2(12., 12.), vec2(184., 26.)),
            egui::TextEdit::singleline(&mut self.query)
                .id(Id::unique("find"))
                .hint_text("在頁面中尋找")
                .char_limit(256)
                .desired_width(184.),
        );
        if std::mem::take(&mut self.focus) || edit.lost_focus() {
            edit.request_focus();
        }
        pal.label(
            ui,
            Rect::from_min_max(r.min + vec2(207., 0.), r.max - vec2(111., 0.)),
            &self.result,
            13.,
            pal.muted,
        );
        let btn = |dx, icon, label| {
            pal.button(
                ui,
                r.right_center() - vec2(dx, 0.),
                icon,
                label,
                true,
                false,
            )
        };
        if btn(21., Icon::Close, "關閉頁內搜尋") {
            return Some(Action::Dismiss);
        }
        let prev = btn(91., Icon::Back, "上一筆");
        let next = btn(56., Icon::Forward, "下一筆");
        if edit.changed() {
            return Some(Action::Match(0));
        }
        if prev || next || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            return Some(Action::Match(if prev || ui.input(|i| i.modifiers.shift) {
                -1
            } else {
                1
            }));
        }
        None
    }
}
pub(super) fn recover_session(ui: &mut Ui, pal: &Palette, tabs: &Tabs) -> Option<Action> {
    let panel = Rect::from_center_size(
        ui.max_rect().center(),
        vec2(540., 400.).min(ui.max_rect().size()),
    );
    pal.scrim(ui);
    pal.pane(ui.painter(), panel, 16, pal.panel);
    let mut box_ui = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(22.)));
    box_ui.visuals_mut().override_text_color = Some(pal.ink);
    box_ui.heading("上次未正常關閉");
    box_ui.add_space(8.);
    box_ui.label(format!(
        "偵測到前一次工作階段異常結束，共可復原 {} 個分頁。",
        tabs.recovery.len()
    ));
    box_ui.add_space(6.);
    box_ui.label("可恢復：分頁順序、工作空間、釘選與資料夾、一般網頁網址及捲動位置（背景分頁將先休眠以節省記憶體）。");
    box_ui.label("無法保證恢復：未提交的表單文字、進行中的上傳、影片播放進度、臨時登入狀態與網頁記憶體暫存。");
    box_ui.add_space(10.);
    let mut choice = None;
    box_ui.horizontal(|ui| {
        if ui.button("復原工作階段").clicked() {
            choice = Some(Action::RecoverSession);
        }
        if ui.button("開始新工作階段").clicked() {
            choice = Some(Action::DiscardSession);
        }
    });
    if choice.is_some() {
        return choice;
    }
    box_ui.add_space(8.);
    box_ui.separator();
    egui::ScrollArea::vertical().show(&mut box_ui, |ui| {
        for item in &tabs.recovery {
            let host = item.url.host_str().unwrap_or(item.url.as_str());
            let title = if item.title.is_empty() {
                host
            } else {
                &item.title
            };
            ui.add(egui::Label::new(format!("{title}  ·  {host}")).truncate())
                .on_hover_text(item.url.as_str());
        }
    });
    None
}

pub(super) fn results(
    ui: &Ui,
    pal: &Palette,
    rect: Rect,
    items: Vec<(String, Action)>,
    cursor: &mut usize,
) -> Option<Action> {
    let mut out = None;
    let len = items.len() + 1;
    *cursor = (*cursor).min(len - 1);
    if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
        *cursor = (*cursor + 1) % len;
    }
    if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
        *cursor = (*cursor + len - 1) % len;
    }
    for (i, (title, action)) in items.into_iter().enumerate() {
        let row = Rect::from_min_size(
            rect.left_bottom() + vec2(-39., 56. + i as f32 * 32.),
            vec2(rect.width() + 78., 31.),
        );
        let res = ui.interact(row, Id::unique(("smart", i)), Sense::click());
        if res.hovered() || *cursor == i + 1 {
            ui.painter().rect_filled(row, 7, pal.hover);
        }
        pal.label(ui, row.shrink2(vec2(10., 0.)), &title, 14., pal.ink);
        if res.clicked() || (*cursor == i + 1 && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            out = Some(action);
        }
    }
    out
}

/// The scripts of the user, and one that waits to be installed.
pub(super) fn scripts(
    ui: &mut Ui,
    pal: &super::glass::Palette,
    scripts: &crate::browser::scripts::Scripts,
) -> Option<Action> {
    use crate::browser::scripts::Command;
    let mut command = None;
    let line = |ui: &mut Ui, text: String| {
        ui.add(egui::Label::new(text).wrap());
    };
    if let Some(offer) = &scripts.offer {
        let about = &offer.about;
        egui::Frame::new()
            .fill(pal.card)
            .stroke(egui::Stroke::new(1., pal.accent))
            .corner_radius(10)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.label(egui::RichText::new(&about.name).size(16.).strong());
                ui.weak(format!(
                    "{}　{}",
                    about.version,
                    offer.from.host_str().unwrap_or("")
                ));
                if !about.description.is_empty() {
                    line(ui, about.description.clone());
                }
                ui.add_space(6.);
                let mut pages = about
                    .pages
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                if about.pages.len() > 6 {
                    pages.push_str(&format!("\n…共 {} 項", about.pages.len()));
                }
                line(ui, format!("在這些網頁執行：\n{pages}"));
                if !about.missing.is_empty() {
                    line(
                        ui,
                        format!(
                            "Wisp 沒有它要求的功能，可能無法完整運作：{}",
                            about.missing.join("、")
                        ),
                    );
                }
                ui.add_space(6.);
                line(
                    ui,
                    "腳本能讀取和更改這些網頁的所有內容，包括你輸入的資料。只安裝你信任的腳本。"
                        .into(),
                );
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    let install = match scripts.installed(about) {
                        Some(old) => format!("更新（目前 {old}）"),
                        None => "安裝".into(),
                    };
                    if ui.button(install).clicked() {
                        command = Some(Command::Install);
                    }
                    if ui.button("取消").clicked() {
                        command = Some(Command::Refuse);
                    }
                });
            });
        ui.add_space(12.);
    }
    if !scripts.notice.is_empty() {
        line(ui, scripts.notice.clone());
        ui.add_space(8.);
    }
    if scripts.list.is_empty() && scripts.offer.is_none() {
        line(
            ui,
            "還沒有腳本。開啟網址以 .user.js 結尾的檔案即可安裝。無痕視窗不執行腳本。".into(),
        );
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, script) in scripts.list.iter().enumerate() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("移除").clicked() {
                            command = Some(Command::Remove(i));
                        }
                        if ui.button(if script.on { "停用" } else { "啟用" }).clicked() {
                            command = Some(Command::Toggle(i));
                        }
                        ui.weak(&script.about.version);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let mut name = egui::RichText::new(&script.about.name);
                            if !script.on {
                                name = name.weak();
                            }
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(&script.about.description);
                        });
                    });
                });
            }
            ui.separator();
            if ui.button("開啟腳本資料夾").clicked() {
                command = Some(Command::Folder);
            }
        });
    command.map(Action::Scripts)
}
