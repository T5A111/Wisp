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
    pub(super) fn show(&mut self, ui: &mut Ui, pal: &Palette) -> Option<Action> {
        use libservo::StorageType;
        let panel = Rect::from_center_size(
            ui.max_rect().center(),
            vec2(560., 450.).min(ui.max_rect().size()),
        );
        ui.painter()
            .rect_filled(ui.max_rect(), 0, egui::Color32::from_black_alpha(100));
        pal.pane(ui.painter(), panel, 16, pal.start);
        if pal.button(
            ui,
            panel.right_top() + vec2(-26., 26.),
            Icon::Close,
            "關閉網站資料",
            true,
            false,
        ) || ui.input(|i| {
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p))
        }) {
            return Some(Action::Dismiss);
        }
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(22.)));
        list.visuals_mut().override_text_color = Some(pal.ink);
        list.heading(format!("網站資料　{}", self.sites.len()));
        list.add_space(12.);
        list.label("管理一般分頁的 Cookie、本機儲存與工作階段儲存。");
        list.label("不含 DRM 分頁、IndexedDB、書籤與瀏覽紀錄。");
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
        egui::ScrollArea::vertical().show(&mut list, |ui| {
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
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("清除…").clicked() {
                        self.confirm = Some(Some(name.clone()));
                    }
                    ui.label(labels);
                    ui.add(egui::Label::new(&name).truncate())
                        .on_hover_text(&name);
                });
            }
        });
        action
    }
}

pub(super) fn downloads(ui: &mut Ui, pal: &Palette, tabs: &Tabs, exiting: bool) -> Option<Action> {
    use crate::browser::downloads::State;
    let panel = Rect::from_center_size(
        ui.max_rect().center(),
        vec2(530., 410.).min(ui.max_rect().size()),
    );
    ui.painter()
        .rect_filled(ui.max_rect(), 0, egui::Color32::from_black_alpha(100));
    pal.pane(ui.painter(), panel, 16, pal.start);
    if pal.button(
        ui,
        panel.right_top() + vec2(-26., 26.),
        Icon::Close,
        "關閉下載管理",
        true,
        false,
    ) || ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p))
    }) {
        return Some(Action::Dismiss);
    }
    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(22.)));
    list.visuals_mut().override_text_color = Some(pal.ink);
    list.heading("下載管理");
    list.add_space(10.);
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
    list.label("本次工作階段　·　儲存到系統下載資料夾");
    if let Some(message) = &tabs.downloads.notice {
        list.label(message);
    }
    if tabs.downloads.jobs.is_empty() {
        list.add_space(24.);
        list.label("尚無下載。右鍵點選公開連結或圖片即可下載。");
    }
    egui::ScrollArea::vertical().show(&mut list, |ui| {
        for job in tabs.downloads.jobs.iter().rev() {
            ui.separator();
            ui.add(egui::Label::new(egui::RichText::new(&job.name).strong()).truncate())
                .on_hover_text(&job.name);
            match job.state() {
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
                        if ui.button("取消").clicked() {
                            job.cancel();
                        }
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
                State::Saving => {
                    ui.label("正在儲存…");
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
                State::Done(path) => {
                    ui.label(format!("已完成　{}", path.display()));
                    if ui.button("複製路徑").clicked() {
                        ui.ctx().copy_text(path.to_string_lossy().into_owned());
                    }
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
    None
}

pub(super) fn suggestions(
    tabs: &Tabs,
    bookmarks: &[(Url, String)],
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
    for (label, list) in [("書籤", bookmarks), ("歷史", history)] {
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
        pal.pane(ui.painter(), r, 12, pal.start);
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
pub(super) fn settings(
    ui: &mut Ui,
    pal: &Palette,
    tabs: &Tabs,
    engine: usize,
    confirm: bool,
) -> Option<Action> {
    let panel = Rect::from_center_size(ui.max_rect().center(), vec2(490., 416.));
    ui.painter()
        .rect_filled(ui.max_rect(), 0, egui::Color32::from_black_alpha(100));
    pal.pane(ui.painter(), panel, 16, pal.start);
    if pal.button(
        ui,
        panel.right_top() + vec2(-26., 26.),
        Icon::Close,
        "關閉設定中心",
        true,
        false,
    ) || ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p))
    }) {
        return Some(Action::Dismiss);
    }
    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(22.)));
    list.visuals_mut().override_text_color = Some(pal.ink);
    list.heading("設定中心");
    list.add_space(12.);
    let mut a = None;
    list.horizontal(|ui| {
        let filter = &tabs.filter;
        if !filter.easylist {
            ui.label("尚未安裝 EasyList");
            return;
        }
        if ui
            .selectable_label(filter.enabled.get(), "攔截廣告 · EasyList")
            .clicked()
        {
            a = Some(Action::Filter(false));
        }
        let url = &tabs.current().url;
        if url.host_str().is_some()
            && ui
                .selectable_label(filter.excepted(url), "本次允許此站")
                .clicked()
        {
            a = Some(Action::Filter(true));
        }
    });
    if cfg!(windows)
        && list
            .selectable_label(tabs.drm.get(), "DRM 白名單使用系統 WebView")
            .clicked()
    {
        a = Some(Action::Drm);
    }
    if list.button("外觀、圖示與網址列　›").clicked() {
        a = Some(Action::Settings);
    }
    list.add_space(10.);
    list.horizontal(|ui| {
        ui.label("搜尋引擎　　　");
        for (i, name) in ["DuckDuckGo", "Google", "Bing"].iter().enumerate() {
            if ui.selectable_label(engine == i, *name).clicked() {
                a = Some(Action::Engine(i));
            }
        }
    });
    list.add_space(10.);
    list.horizontal(|ui| {
        ui.label(format!("休眠 {} 秒　", tabs.delay.as_secs()));
        for m in [1, 5, 15, 30] {
            if ui
                .selectable_label(tabs.delay.as_secs() == m * 60, format!("{m} 分鐘"))
                .clicked()
            {
                a = Some(Action::Delay(m * 60));
            }
        }
    });
    list.add_space(10.);
    list.horizontal(|ui| {
        ui.label("隱私權　　　　");
        #[cfg(windows)]
        if ui.button("密碼管理…").clicked() {
            a = Some(Action::Passwords);
        }
        if ui.button("網站資料…").clicked() {
            a = Some(Action::SiteData);
        }
        if ui
            .button(if confirm {
                "確定清除全部瀏覽紀錄"
            } else {
                "清除瀏覽紀錄…"
            })
            .clicked()
        {
            a = Some(Action::Clear(confirm));
        }
    });
    list.add_space(12.);
    list.separator();
    list.label("Ctrl+F　頁內搜尋　　　Ctrl + / − / 0　縮放與重設");
    list.label("Ctrl+Shift+T　復原分頁　　　F11　全螢幕");
    list.label("Ctrl+K　智慧搜尋　　　Ctrl+Shift+L　切換排列");
    list.add_space(6.);
    list.label(format!(
        "Wisp {}　·　{} 個分頁",
        env!("CARGO_PKG_VERSION"),
        tabs.items.len()
    ));
    a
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
