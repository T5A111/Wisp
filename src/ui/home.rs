use super::{
    chrome_overlay::Action,
    favicon::{self, Favicon},
    glass::Palette,
    icons::{self, Icon},
};
use crate::browser::storage::{Site, Storage};
use chrono::{Datelike, Timelike};
use egui::{
    Align2, Color32 as C, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui,
    pos2, vec2,
};
use url::Url;

#[derive(Default)]
pub struct Home {
    wallpaper: Option<TextureHandle>,
    sites: Vec<Site>,
    images: Vec<Option<Favicon>>,
    pub icons: favicon::IconCache,
    pub focus: bool,
    edit: Option<usize>,
    name: String,
    target: String,
    error: String,
    drag: Option<(bool, usize)>,
    pub color: bool,
}

/// Text that lies directly on the wallpaper.
fn front(pal: &Palette) -> C {
    if pal.dark { C::WHITE } else { pal.ink }
}

impl Home {
    pub(super) fn cached_icon(&self, url: &Url) -> Option<&Favicon> {
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        if let Some(icon) = self.icons.get(url) {
            return Some(icon);
        }
        self.sites
            .iter()
            .zip(&self.images)
            .find_map(|(site, icon)| {
                (site.url.scheme() == url.scheme()
                    && site.url.host_str() == url.host_str()
                    && site.url.port() == url.port())
                .then_some(icon.as_ref())
                .flatten()
            })
    }
    pub(super) fn release_wallpaper(&mut self) {
        self.wallpaper = None;
    }
    pub fn load(&mut self, ctx: &egui::Context, db: &Storage, color: bool) -> rusqlite::Result<()> {
        self.sites = db.sites()?;
        self.refresh(ctx, color);
        Ok(())
    }
    pub fn refresh(&mut self, ctx: &egui::Context, color: bool) {
        if self.color != color {
            self.icons.clear();
        }
        self.color = color;
        self.images = self
            .sites
            .iter()
            .map(|s| {
                let builtin: &[u8] = match s.url.host_str()? {
                    "www.google.com" => include_bytes!("../../assets/sites/google.png"),
                    "github.com" => include_bytes!("../../assets/sites/github.png"),
                    "www.youtube.com" => include_bytes!("../../assets/sites/youtube.png"),
                    _ => &[],
                };
                let data = s.rgba.clone().filter(|v| favicon::usable(v)).or_else(|| {
                    let img = image::load_from_memory(builtin).ok()?.into_rgba8();
                    favicon::thumbnail(img)
                })?;
                Some(self.icons.upload(ctx, &s.url, data.into(), color))
            })
            .collect();
    }
    pub fn update(&mut self, db: &Storage, url: &Url, icon: &Favicon) {
        let mut changed = false;
        for (s, image) in self.sites.iter_mut().zip(&mut self.images) {
            if s.url.origin() == url.origin() && s.rgba.as_deref() != Some(icon.rgba.as_ref()) {
                s.rgba = Some(icon.rgba.to_vec());
                *image = Some(icon.clone());
                changed = true;
            }
        }
        if changed {
            if let Err(e) = db.save_sites(&self.sites) {
                eprintln!("Shortcut icon: {e}");
            }
        }
    }
    pub fn begin(&mut self, index: Option<usize>, url: Option<&Url>, title: Option<String>) {
        self.edit = index;
        self.error.clear();
        let site = index.and_then(|i| self.sites.get(i));
        let current =
            url.filter(|u| matches!(u.scheme(), "https" | "http") && u.password().is_none());
        self.name = site
            .map(|s| s.name.clone())
            .or_else(|| current.and(title))
            .unwrap_or_default();
        self.target = site
            .map(|s| &s.url)
            .or(current)
            .map(ToString::to_string)
            .unwrap_or_default();
    }
    pub(super) fn editor(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        db: &Storage,
        icon: Option<(&Url, &Favicon)>,
    ) -> Option<Action> {
        let p = ui.painter().clone();
        let full = ui.max_rect();
        let panel = Rect::from_center_size(full.center(), vec2(410., 254.));
        let at = |x, y| panel.min + vec2(x, y);
        pal.scrim(ui);
        pal.pane(&p, panel, 16, pal.panel);
        if ui.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|pt| !panel.contains(pt))
        }) {
            return Some(Action::Dismiss);
        }
        p.text(
            at(22., 30.),
            Align2::LEFT_CENTER,
            if self.edit.is_some() {
                "編輯常用網站"
            } else {
                "新增常用網站"
            },
            FontId::proportional(17.),
            pal.ink,
        );
        if pal.button(
            ui,
            at(383., 30.),
            Icon::Close,
            "關閉常用網站設定",
            true,
            false,
        ) {
            return Some(Action::Dismiss);
        }
        for (y, label, value) in [
            (58., "名稱（可留空）", &mut self.name),
            (110., "網址，如 example.com", &mut self.target),
        ] {
            let r = Rect::from_min_size(at(20., y), vec2(370., 40.));
            p.rect_filled(r, 8, pal.well);
            if value.is_empty() {
                p.text(
                    r.left_center() + vec2(14., 0.),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(14.),
                    pal.muted,
                );
            }
            ui.place(
                r.shrink2(vec2(12., 9.)),
                egui::TextEdit::singleline(value)
                    .id(Id::unique(label))
                    .desired_width(346.)
                    .font(FontId::proportional(15.))
                    .frame(egui::Frame::NONE)
                    .text_color(pal.ink),
            );
        }
        p.text(
            at(22., 174.),
            Align2::LEFT_CENTER,
            &self.error,
            FontId::proportional(13.),
            pal.muted,
        );
        let button = |x, label: &str, primary| {
            let r = Rect::from_min_size(at(x, 196.), vec2(88., 36.));
            let res = ui.interact(r, Id::unique(("shortcut-editor", label)), Sense::click());
            p.rect_filled(
                r,
                9,
                if primary {
                    pal.accent
                } else if res.hovered() {
                    pal.card
                } else {
                    pal.hover
                },
            );
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(14.),
                if primary { pal.on_accent } else { pal.ink },
            );
            res.clicked()
        };
        let mut next;
        if let Some(i) = self.edit
            && button(20., "移除", false)
        {
            next = self.sites.clone();
            next.remove(i);
        } else if button(302., "儲存", true) || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            next = self.sites.clone();
            let raw = self.target.trim();
            let Some(url) = Url::parse(raw)
                .or_else(|_| Url::parse(&format!("https://{raw}")))
                .ok()
                .filter(|u| {
                    matches!(u.scheme(), "https" | "http")
                        && u.has_host()
                        && u.username().is_empty()
                        && u.password().is_none()
                })
            else {
                self.error = "請輸入有效的 HTTP 或 HTTPS 網址".into();
                return None;
            };
            if next
                .iter()
                .enumerate()
                .any(|(i, s)| Some(i) != self.edit && s.url == url)
            {
                self.error = "此網址已在常用網站中".into();
                return None;
            }
            let name = if self.name.trim().is_empty() {
                url.host_str().unwrap_or("").to_string()
            } else {
                self.name.trim().chars().take(40).collect()
            };
            let rgba = icon
                .filter(|(u, _)| u.origin() == url.origin())
                .map(|(_, i)| i.rgba.to_vec())
                .or_else(|| {
                    next.iter()
                        .find(|s| s.url.origin() == url.origin())
                        .and_then(|s| s.rgba.clone())
                });
            let site = Site { url, name, rgba };
            if let Some(i) = self.edit {
                next[i] = site;
            } else {
                next.push(site);
            }
        } else {
            return None;
        }
        if db.save_sites(&next).is_err() {
            self.error = "無法寫入常用網站，請重試".into();
            return None;
        }
        self.sites = next;
        self.refresh(ui.ctx(), self.color);
        Some(Action::Dismiss)
    }

    pub(super) fn tiles(
        &mut self,
        ui: &Ui,
        pal: &Palette,
        db: &Storage,
        area: Rect,
        side: bool,
    ) -> Option<Action> {
        let count = (self.sites.len() + 1).min(7);
        let cols = if side {
            4
        } else {
            ((area.width() / 74.) as usize).clamp(4, 7).min(count)
        };
        let pitch = (area.width() / cols as f32).min(if side { 64. } else { 92. });
        let height = if side { 44. } else { 80. };
        let p = ui.painter().with_clip_rect(area);
        let mut action = None;
        let mut drop_at = None;
        let front = front(pal);
        for i in 0..count {
            let col = i % cols;
            let row = i / cols;
            let row_count = if side {
                cols
            } else {
                (count - row * cols).min(cols)
            };
            let c = pos2(
                area.center().x + (col as f32 + 0.5 - row_count as f32 / 2.) * pitch,
                area.top() + row as f32 * height + if side { 21. } else { 26. },
            );
            let r = Rect::from_center_size(
                c,
                if side {
                    vec2(pitch - 6., 36.)
                } else {
                    vec2(46., 46.)
                },
            );
            let site = self.sites.get(i);
            let res = ui.interact(
                r,
                Id::unique(("shortcut", side, i)),
                Sense::click_and_drag(),
            );
            let over = res.hovered() || res.has_focus();
            let base = if side { pal.field } else { pal.panel };
            let fill = if over {
                base.lerp_to_gamma(pal.ink, 0.1)
            } else {
                base
            };
            p.rect_filled(r, if side { 9 } else { 14 }, fill);
            p.rect_stroke(
                r,
                if side { 9 } else { 14 },
                Stroke::new(1., pal.line),
                StrokeKind::Inside,
            );
            let ink = pal.ink;
            let Some(site) = site else {
                icons::draw(&p, c, Icon::Plus, ink, false);
                if res.on_hover_text("新增常用網站").clicked() {
                    action = Some(Action::Site(None));
                }
                continue;
            };
            if let Some(img) = &self.images[i] {
                let size = if side { 19. } else { 24. };
                if let Some(bg) = img.backing(ink) {
                    p.rect_filled(
                        Rect::from_center_size(c, vec2(size, size)).expand(1.5),
                        5,
                        bg,
                    );
                }
                p.image(
                    img.texture.id(),
                    Rect::from_center_size(c, vec2(size, size)),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    C::WHITE,
                );
            } else {
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    site.name
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                    FontId::proportional(18.),
                    ink,
                );
            }
            if !side {
                let mut label = site.name.clone();
                while p
                    .layout_no_wrap(label.clone(), FontId::proportional(13.), C::WHITE)
                    .size()
                    .x
                    > pitch - 5.
                    && !label.is_empty()
                {
                    label.pop();
                }
                if label != site.name {
                    label.pop();
                    label.push('…');
                }
                p.text(
                    c + vec2(0., 38.),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(13.),
                    front,
                );
            }
            if res.clicked() {
                action = Some(Action::Go(site.url.clone()));
            }
            if res.secondary_clicked() {
                action = Some(Action::Site(Some(i)));
            }
            if res.drag_started() {
                self.drag = Some((side, i));
            }
            if let Some((from_side, src)) = self.drag
                && from_side == side
                && res.contains_pointer()
                && src != i
            {
                p.rect_stroke(r, 10, Stroke::new(1.5, ink), StrokeKind::Inside);
                drop_at = Some((src, i));
            }
            res.on_hover_text(format!("{} · 右鍵編輯，拖曳排序", site.name));
        }
        if ui.input(|i| i.pointer.any_released()) && self.drag.is_some_and(|(s, _)| s == side) {
            self.drag = None;
            if let Some((src, dst)) = drop_at
                && src < self.sites.len()
            {
                let mut next = self.sites.clone();
                let entry = next.remove(src);
                next.insert(dst, entry);
                if let Err(e) = db.save_sites(&next) {
                    eprintln!("Shortcut reorder: {e}");
                } else {
                    self.sites = next;
                    self.refresh(ui.ctx(), self.color);
                    ui.ctx().request_repaint();
                }
            }
        }
        action
    }
    pub fn rows(&self) -> usize {
        (self.sites.len() + 1).min(7).div_ceil(4)
    }
    pub(super) fn page(
        &mut self,
        ui: &Ui,
        page: Rect,
        pal: &Palette,
        db: &Storage,
    ) -> (Rect, Option<Action>) {
        let tex = self.wallpaper.get_or_insert_with(|| {
            let img = image::load_from_memory(include_bytes!("../../assets/mist.png"))
                .expect("bundled wallpaper")
                .into_rgb8();
            ui.ctx().load_texture(
                "Mist",
                egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], &img),
                egui::TextureOptions::LINEAR,
            )
        });
        let p = ui.painter().with_clip_rect(page);
        let ratio = page.aspect_ratio() / (tex.resolution_vec2().x / tex.resolution_vec2().y);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(ratio.min(1.), (1. / ratio).min(1.)));
        p.image(
            tex.id(),
            page,
            uv,
            C::from_gray(if pal.dark { 184 } else { 255 }),
        );
        if !pal.dark {
            // Haze over the same picture, so it stays quiet behind dark text.
            p.rect_filled(page, 0, C::from_rgba_unmultiplied(236, 242, 244, 178));
        }
        let front = front(pal);
        let now = chrono::Local::now();
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs((60 - now.second()) as u64));
        let compact = page.height() < 460.;
        let y = page.top() + if compact { 94. } else { page.height() * 0.45 };
        let c = pos2(page.center().x, y);
        let date = format!(
            "{} 月 {} 日    星期{}",
            now.month(),
            now.day(),
            ["一", "二", "三", "四", "五", "六", "日"]
                [now.weekday().num_days_from_monday() as usize]
        );
        if !compact {
            p.text(
                c - vec2(0., 124.),
                Align2::CENTER_CENTER,
                now.format("%H:%M").to_string(),
                FontId::new(84., egui::FontFamily::Name("Clock".into())),
                front,
            );
        }
        p.text(
            c - vec2(0., if compact { 55. } else { 64. }),
            Align2::CENTER_CENTER,
            date,
            FontId::proportional(15.),
            front,
        );
        let r = Rect::from_center_size(c, vec2((page.width() - 44.).min(520.), 50.));
        pal.pane(&p, r, 12, pal.panel);
        icons::draw(
            &p,
            r.left_center() + vec2(27., 0.),
            Icon::Search,
            pal.muted,
            false,
        );
        let area = Rect::from_min_max(pos2(page.left() + 10., y + 52.), page.max - vec2(10., 0.));
        (
            r.shrink2(vec2(48., 13.)),
            self.tiles(ui, pal, db, area, false),
        )
    }
}
