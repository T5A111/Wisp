use super::{chrome_overlay::Action, glass::Palette};
use crate::browser::credentials::{CopyLease, Site};
use egui::{Id, Ui, vec2};
use winit::window::Window;
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Passwords {
    site: Option<Site>,
    saved: Vec<String>,
    user: String,
    password: Zeroizing<String>,
    deleting: Option<String>,
    failed: bool,
    message: &'static str,
}

impl Passwords {
    fn forget_edit(ctx: &egui::Context) {
        for key in ["vault-user", "vault-secret"] {
            let id = Id::unique(key);
            ctx.memory_mut(|m| m.surrender_focus(id));
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
        }
    }
    pub fn close(&mut self, ctx: &egui::Context) {
        Self::forget_edit(ctx);
        *self = Self::default();
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        window: &Window,
        site: &Site,
        lease: &mut Option<CopyLease>,
    ) -> Option<Action> {
        let Some(mut body) = pal.sheet(ui, vec2(490., 430.), "密碼管理") else {
            return Some(Action::Dismiss);
        };
        if self.site.is_none() {
            match site.accounts() {
                Ok(saved) => self.saved = saved,
                Err(_) => self.failed = true,
            }
            self.site = Some(site.clone());
        }
        let site = self.site.as_ref().unwrap();
        body.label(egui::RichText::new(site.label()).strong());
        if self.failed {
            body.label("無法讀取 Windows 認證管理員，請關閉後再試。");
            return None;
        }
        if let Some(name) = self.deleting.clone() {
            body.label(format!("確定刪除「{name}」的帳密？無法復原。"));
            body.horizontal(|ui| {
                if ui.button("取消").clicked() {
                    self.deleting = None;
                }
                if ui.button("確定刪除").clicked() {
                    if site.delete(&name).is_ok() {
                        self.saved.retain(|saved| *saved != name);
                        self.user.clear();
                        self.password = Default::default();
                        Self::forget_edit(ui.ctx());
                        self.message = "已刪除帳密";
                    } else {
                        self.message = "無法刪除，請重新開啟密碼管理。";
                    }
                    self.deleting = None;
                }
            });
            return None;
        }
        if self.saved.is_empty() {
            body.label("這個網站尚未儲存帳密。");
        }
        egui::ScrollArea::vertical()
            .id_salt("accounts")
            .max_height(114.)
            .show(&mut body, |ui| {
                for name in &self.saved {
                    ui.horizontal(|ui| {
                        if ui.button("複製密碼").clicked() {
                            self.message = match site.copy(window, name) {
                                Ok(copy) => {
                                    *lease = Some(copy);
                                    "已複製，30 秒後嘗試清除剪貼簿。"
                                }
                                Err(_) => "無法複製，請重新開啟密碼管理。",
                            };
                        }
                        if ui.button("刪除…").clicked() {
                            self.deleting = Some(name.clone());
                        }
                        ui.add(egui::Label::new(name).truncate())
                            .on_hover_text(name);
                    });
                }
            });
        body.separator();
        body.label("帳號");
        body.add(
            egui::TextEdit::singleline(&mut self.user)
                .id(Id::unique("vault-user"))
                .desired_width(f32::INFINITY),
        );
        body.label("密碼");
        body.add(
            egui::TextEdit::singleline(&mut *self.password)
                .id(Id::unique("vault-secret"))
                .password(true)
                .desired_width(f32::INFINITY)
                .hint_text("輸入要儲存的密碼"),
        );
        body.add_space(10.);
        let known = self.saved.contains(&self.user);
        let label = if known {
            "更新這個帳號的密碼"
        } else {
            "新增帳號"
        };
        if body
            .add_enabled(
                !self.user.trim().is_empty() && !self.password.is_empty(),
                egui::Button::new(label),
            )
            .clicked()
        {
            match site.save(&self.user, &self.password) {
                Ok(()) => {
                    if !known {
                        self.saved.push(std::mem::take(&mut self.user));
                    }
                    self.password = Default::default();
                    Self::forget_edit(body.ctx());
                    self.message = "已儲存至 Windows 認證管理員。";
                }
                Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                    self.message = "帳號或密碼過長，或含無效字元。"
                }
                Err(_) => self.message = "Windows 認證管理員無法儲存。",
            }
        }
        body.label(self.message);
        None
    }
}
