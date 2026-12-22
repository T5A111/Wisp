//! Users and backups in the settings, and the round picture of a user.
use super::{
    chrome_overlay::Action,
    glass::{Palette, strong},
};
use crate::browser::{
    backup,
    users::{self, User},
};
use egui::{Align2, Color32 as Color, FontId, Id, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::sync::Arc;
use zeroize::Zeroizing;

/// White text stays readable on each of them, in every theme.
const COLORS: [Color; users::COLORS] = [
    Color::from_rgb(47, 111, 98),
    Color::from_rgb(58, 98, 158),
    Color::from_rgb(122, 82, 150),
    Color::from_rgb(168, 72, 88),
    Color::from_rgb(158, 92, 40),
    Color::from_rgb(88, 98, 108),
];
const FIELDS: [&str; 3] = ["user-name", "backup-password", "backup-again"];

pub(super) fn avatar(p: &egui::Painter, at: Pos2, radius: f32, user: &User) {
    p.circle_filled(at, radius, COLORS[user.color % COLORS.len()]);
    p.text(
        at,
        Align2::CENTER_CENTER,
        user.initial(),
        strong(radius),
        Color::WHITE,
    );
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Page {
    /// Nothing means a new user.
    Edit(Option<usize>),
    Export,
    Import,
}

/// What is being typed on one of these pages.
#[derive(Default)]
pub(super) struct Form {
    name: String,
    color: usize,
    password: Zeroizing<String>,
    again: Zeroizing<String>,
    passwords: bool,
    history: bool,
    file: Option<(String, Arc<Vec<u8>>)>,
    /// Deleting a user takes a second click.
    deleting: bool,
    pub busy: bool,
    pub notice: String,
}

impl Form {
    pub fn new(page: Page, list: &[User]) -> Self {
        let mut form = Self {
            history: true,
            ..Default::default()
        };
        if let Page::Edit(i) = page {
            match i.and_then(|i| list.get(i)) {
                Some(user) => {
                    form.name = user.name.clone();
                    form.color = user.color;
                }
                None => form.color = list.len() % COLORS.len(),
            }
        }
        form
    }
    /// The fields keep what was typed, passwords included, until they are told.
    pub fn forget(ctx: &egui::Context) {
        for key in FIELDS {
            let id = Id::unique(key);
            ctx.memory_mut(|m| m.surrender_focus(id));
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
        }
    }
    pub fn chosen(&mut self, name: String, content: Arc<Vec<u8>>) {
        self.file = Some((name, content));
        self.notice.clear();
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        page: Page,
        list: &[User],
    ) -> Option<Action> {
        let mut action = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                action = match page {
                    Page::Edit(i) => self.edit(ui, pal, i.and_then(|i| list.get(i))),
                    Page::Export => self.export(ui, pal),
                    Page::Import => self.import(ui, pal),
                };
                if !self.notice.is_empty() {
                    ui.add_space(6.);
                    ui.label(&self.notice);
                }
            });
        action
    }

    fn edit(&mut self, ui: &mut Ui, pal: &Palette, user: Option<&User>) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(72., 64.), Sense::hover());
            let look = User {
                id: String::new(),
                name: self.name.trim().into(),
                color: self.color,
            };
            avatar(ui.painter(), r.left_center() + vec2(28., 0.), 28., &look);
            ui.vertical(|ui| {
                note(ui, pal, "名稱");
                let edit = field(ui, FIELDS[0], &mut self.name, false);
                if edit.changed() {
                    self.notice.clear();
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    action = self.save(user);
                }
            });
        });
        ui.add_space(6.);
        note(ui, pal, "顏色");
        let (row, _) = ui.allocate_exact_size(vec2(COLORS.len() as f32 * 42., 36.), Sense::hover());
        for (i, color) in COLORS.into_iter().enumerate() {
            let at = pos2(row.left() + 16. + i as f32 * 42., row.center().y);
            let r = Rect::from_center_size(at, vec2(34., 34.));
            let response = ui
                .interact(r, Id::unique(("user-color", i)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().circle_filled(at, 12., color);
            if self.color == i || response.hovered() || response.has_focus() {
                let edge = if self.color == i { pal.ink } else { pal.muted };
                ui.painter().circle_stroke(at, 15.5, Stroke::new(1.5, edge));
            }
            if response.clicked() {
                self.color = i;
            }
        }
        ui.add_space(10.);
        let ready = !self.name.trim().is_empty();
        let label = if user.is_some() {
            "儲存"
        } else {
            "新增使用者"
        };
        if button(ui, "user-save", label, ready) {
            action = self.save(user);
        }
        match user {
            None => {
                ui.add_space(6.);
                note(
                    ui,
                    pal,
                    "每位使用者有自己的設定、書籤、歷史紀錄、密碼與登入狀態，並使用各自的視窗。",
                );
                note(
                    ui,
                    pal,
                    "能使用這個 Windows 帳戶的人，都可以開啟這裡的每位使用者。",
                );
            }
            Some(user) if user.id != users::FIRST && user.id != users::current() => {
                ui.add_space(18.);
                ui.separator();
                ui.add_space(6.);
                if self.deleting {
                    ui.label(format!(
                        "「{}」的書籤、歷史紀錄、密碼與登入狀態都會刪除，無法復原。",
                        user.name
                    ));
                    ui.horizontal(|ui| {
                        if button(ui, "user-keep", "取消", true) {
                            self.deleting = false;
                        }
                        if button(ui, "user-delete", "確定刪除", true) {
                            self.deleting = false;
                            action = Some(Action::RemoveUser(user.id.clone()));
                        }
                    });
                } else if button(ui, "user-remove", "刪除這位使用者…", true) {
                    self.deleting = true;
                    self.notice.clear();
                }
            }
            _ => {}
        }
        action
    }
    fn save(&self, user: Option<&User>) -> Option<Action> {
        let name = users::clean(&self.name)?;
        Some(Action::SaveUser(
            user.map(|u| u.id.clone()),
            name,
            self.color,
        ))
    }

    fn export(&mut self, ui: &mut Ui, pal: &Palette) -> Option<Action> {
        ui.label("備份包含設定、書籤、新分頁的捷徑與網站權限。整個檔案會以你設定的密碼加密。");
        ui.add_space(4.);
        ui.checkbox(&mut self.history, "包含瀏覽紀錄");
        ui.checkbox(&mut self.passwords, "包含已儲存的網站密碼");
        ui.add_space(8.);
        note(ui, pal, "備份密碼（至少 8 個字元）");
        let first = field(ui, FIELDS[1], &mut self.password, true);
        note(ui, pal, "再輸入一次");
        let second = field(ui, FIELDS[2], &mut self.again, true);
        if first.changed() || second.changed() {
            self.notice.clear();
        }
        let long = self.password.chars().count() >= backup::SHORTEST;
        let same = *self.password == *self.again;
        let hint = if !self.password.is_empty() && !long {
            "密碼太短"
        } else if !self.again.is_empty() && !same {
            "兩次輸入的密碼不同"
        } else {
            ""
        };
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
        pal.label(ui, r, hint, 12.5, pal.ink);
        let label = if self.busy {
            "匯出中…"
        } else {
            "選擇位置並匯出…"
        };
        let mut action = None;
        if button(ui, "backup-export", label, long && same && !self.busy) {
            self.busy = true;
            self.notice.clear();
            action = Some(Action::Export {
                password: self.password.clone(),
                passwords: self.passwords,
                history: self.history,
            });
        }
        ui.add_space(6.);
        note(ui, pal, "請記住這組密碼。忘記後，任何人都無法開啟備份。");
        note(ui, pal, "備份不含網站的登入狀態，還原後需要重新登入網站。");
        action
    }

    fn import(&mut self, ui: &mut Ui, pal: &Palette) -> Option<Action> {
        let mut action = None;
        ui.label("選擇從 Wisp 匯出的備份檔，並輸入匯出時設定的密碼。");
        ui.add_space(4.);
        ui.horizontal(|ui| {
            if button(ui, "backup-pick", "選擇備份檔…", !self.busy) {
                action = Some(Action::PickBackup);
            }
            let name = self.file.as_ref().map_or("尚未選擇", |(name, _)| name);
            ui.add(egui::Label::new(name).truncate());
        });
        ui.add_space(4.);
        note(ui, pal, "備份密碼");
        if field(ui, FIELDS[1], &mut self.password, true).changed() {
            self.notice.clear();
        }
        ui.add_space(8.);
        let ready = self.file.is_some() && !self.password.is_empty() && !self.busy;
        ui.horizontal_wrapped(|ui| {
            for (key, label, new) in [
                ("backup-new", "建立成新使用者", true),
                ("backup-here", "還原到目前的使用者", false),
            ] {
                if button(ui, key, label, ready)
                    && let Some((_, content)) = &self.file
                {
                    self.busy = true;
                    self.notice.clear();
                    action = Some(Action::Import(content.clone(), self.password.clone(), new));
                }
            }
        });
        ui.add_space(6.);
        if self.busy {
            ui.label("還原中…");
        }
        note(
            ui,
            pal,
            "還原到目前的使用者時，設定會換成備份中的設定，書籤與紀錄會合併，已儲存的密碼不會被覆蓋。",
        );
        action
    }
}

pub(super) fn note(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.label(egui::RichText::new(text).size(13.).color(pal.muted));
}

fn field(ui: &mut Ui, key: &str, text: &mut String, secret: bool) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .id(Id::unique(key))
            .password(secret)
            .font(FontId::proportional(14.))
            .margin(vec2(10., 7.))
            .char_limit(if secret { 256 } else { 24 })
            .desired_width(ui.available_width().min(300.) - 20.),
    )
}

/// A button that keeps its identity when its text changes.
pub(super) fn button(ui: &mut Ui, key: &str, label: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    let id = Id::unique(("button", key));
    // Tests find the button by this name.
    if cfg!(test) {
        ui.interact(response.rect, id, Sense::hover());
    }
    response.clicked()
}
