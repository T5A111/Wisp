//! Requests made by page content. Every panel names the requesting site so it
//! cannot be mistaken for a message from Wisp itself.
use super::{
    chrome_overlay::Action,
    glass::Palette,
    icons::{self, Icon},
};
use crate::browser::permissions::Feature;
use crate::engine::prompts::{Kind, Prompt, Reply};
use egui::{Id, Key, Rect, Sense, Ui, pos2, vec2};
use libservo::{SelectElement, SelectElementOptionOrOptgroup, SimpleDialog};
use std::time::{Duration, Instant};

const FIELDS: [&str; 3] = ["page-prompt", "page-auth-user", "page-auth-secret"];
const ROW: f32 = 30.;
/// Ignore clicks that were meant for the page underneath.
const GUARD: Duration = Duration::from_millis(400);

/// Text edit undo history must not outlive an answered request.
pub(super) fn forget(ctx: &egui::Context) {
    for key in FIELDS {
        let id = Id::unique(key);
        ctx.memory_mut(|m| m.surrender_focus(id));
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
    }
}

pub(super) fn show(
    ui: &mut Ui,
    pal: &Palette,
    prompt: &mut Prompt,
    page: Rect,
    scale: f32,
) -> Option<Action> {
    if let Kind::Select {
        select, highlight, ..
    } = &mut prompt.kind
    {
        return picker(ui, pal, select, highlight, &mut prompt.fresh, page, scale)
            .map(Action::Answer);
    }
    let width = 440_f32.min(page.width() - 24.).max(220.);
    let height = match &prompt.kind {
        Kind::Dialog { dialog, .. } => {
            // Estimate wrapped lines. Longer messages scroll inside the panel.
            let columns = ((width - 40.) / 13.).max(1.) as usize;
            let lines: usize = dialog
                .message()
                .lines()
                .take(6)
                .map(|line| line.chars().take(400).count().div_ceil(columns).max(1))
                .sum();
            let field = matches!(dialog, SimpleDialog::Prompt(_));
            134. + (lines as f32 * 19.).clamp(19., 110.) + if field { 44. } else { 0. }
        }
        Kind::Permission { .. } => 154.,
        Kind::Protected => 184.,
        #[cfg(windows)]
        Kind::Save { .. } => 208.,
        _ => 274.,
    };
    let panel = Rect::from_center_size(
        pos2(page.center().x, page.top() + height / 2. + 24.),
        vec2(width, height),
    );
    ui.painter()
        .rect_filled(page, 0, egui::Color32::from_black_alpha(90));
    pal.pane(ui.painter(), panel, 14, pal.panel);
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(20.)));
    body.visuals_mut().override_text_color = Some(pal.ink);
    let mut reply = None;
    let mut cancel = true;
    let fresh = std::mem::take(&mut prompt.fresh);
    let field = |ui: &mut Ui, key: usize, text: &mut dyn egui::TextBuffer, hint: &str| {
        let id = Id::unique(FIELDS[key]);
        ui.add(
            egui::TextEdit::singleline(text)
                .id(id)
                .password(key == 2)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if fresh && key != 2 {
            ui.memory_mut(|m| m.request_focus(id));
        }
    };
    match &mut prompt.kind {
        Kind::Dialog { dialog, value } => {
            body.add(
                egui::Label::new(egui::RichText::new(format!("{} 顯示", prompt.source)).strong())
                    .truncate(),
            )
            .on_hover_text(&prompt.source);
            body.add_space(8.);
            // Page text is untrusted. Bound layout work for huge messages.
            let text: String = dialog.message().chars().take(4000).collect();
            egui::ScrollArea::vertical()
                .max_height(110.)
                .auto_shrink([false, true])
                .show(&mut body, |ui| ui.label(text));
            body.add_space(8.);
            cancel = !matches!(dialog, SimpleDialog::Alert(_));
            if matches!(dialog, SimpleDialog::Prompt(_)) {
                field(&mut body, 0, value, "");
                body.add_space(8.);
            }
        }
        Kind::Auth {
            request,
            user,
            password,
        } => {
            let origin = request.url().origin().ascii_serialization();
            body.heading(if request.for_proxy() {
                "Proxy 需要登入"
            } else {
                "網站需要登入"
            });
            body.add_space(6.);
            body.add(egui::Label::new(&origin).truncate())
                .on_hover_text(&origin);
            if request.url().scheme() != "https" {
                body.label("連線未加密，他人可能讀取你輸入的帳號與密碼。");
            }
            body.add_space(8.);
            field(&mut body, 1, user, "使用者名稱");
            body.add_space(6.);
            field(&mut body, 2, &mut **password, "密碼");
            body.add_space(10.);
        }
        Kind::Permission { feature, .. } => {
            body.add(egui::Label::new(egui::RichText::new(&prompt.source).strong()).truncate())
                .on_hover_text(&prompt.source);
            body.add_space(8.);
            let (question, yes) = match feature {
                Feature::Location => ("想要知道你的位置", "允許"),
                Feature::Notifications => ("想要顯示通知", "允許"),
                Feature::Clipboard => ("想要讀取你複製的內容", "貼上"),
                Feature::Passwords | Feature::Protected => unreachable!("asked by Wisp"),
            };
            body.label(question);
            body.add_space(14.);
            // A page can time its request to a click it expects.
            let opened = body.ctx().data_mut(|d| {
                let now = Instant::now();
                *d.get_temp_mut_or(Id::unique("permission-shown"), now)
            });
            let opened = if fresh { Instant::now() } else { opened };
            body.ctx()
                .data_mut(|d| d.insert_temp(Id::unique("permission-shown"), opened));
            let left = GUARD.saturating_sub(opened.elapsed());
            if !left.is_zero() {
                body.ctx().request_repaint_after(left);
            }
            body.add_enabled_ui(left.is_zero(), |ui| {
                ui.horizontal(|ui| {
                    if ui.button(yes).clicked() {
                        reply = Some(Reply::Accept);
                    }
                    if ui.button("封鎖這個網站").clicked() {
                        reply = Some(Reply::Block);
                    }
                    if ui.button("這次不要").clicked() {
                        reply = Some(Reply::Cancel);
                    }
                });
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                reply = Some(Reply::Cancel);
            }
            return reply.map(Action::Answer);
        }
        Kind::Protected => {
            body.heading("這個網站的影音受到保護");
            body.add_space(6.);
            body.add(egui::Label::new(&prompt.source).truncate())
                .on_hover_text(&prompt.source);
            body.add_space(8.);
            body.label("需要用 Windows 內建的元件開啟才能播放，之後可能要重新登入一次。");
            body.add_space(12.);
            body.horizontal(|ui| {
                if ui.button("用內建元件開啟").clicked() {
                    reply = Some(Reply::Accept);
                }
                if ui.button("這次不要").clicked() {
                    reply = Some(Reply::Cancel);
                }
                if ui.button("這個網站永不詢問").clicked() {
                    reply = Some(Reply::Block);
                }
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                reply = Some(Reply::Cancel);
            }
            return reply.map(Action::Answer);
        }
        #[cfg(windows)]
        Kind::Save {
            site,
            user,
            replaces,
            ..
        } => {
            body.heading(if *replaces {
                "更新這個網站的密碼？"
            } else {
                "儲存這個網站的密碼？"
            });
            body.add_space(6.);
            body.add(egui::Label::new(site.label()).truncate())
                .on_hover_text(site.label());
            body.add_space(8.);
            field(&mut body, 1, user, "帳號");
            body.add_space(12.);
            let ready = !user.trim().is_empty();
            body.horizontal(|ui| {
                let label = if *replaces { "更新" } else { "儲存" };
                if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                    reply = Some(Reply::Accept);
                }
                if ui.button("這次不要").clicked() {
                    reply = Some(Reply::Cancel);
                }
                if ui.button("這個網站永不詢問").clicked() {
                    reply = Some(Reply::Block);
                }
            });
            ui.input(|i| {
                if i.key_pressed(Key::Escape) {
                    reply = Some(Reply::Cancel);
                } else if ready && i.key_pressed(Key::Enter) {
                    reply = Some(Reply::Accept);
                }
            });
            return reply.map(Action::Answer);
        }
        Kind::Select { .. } => unreachable!(),
    }
    body.horizontal(|ui| {
        if ui.button("確定").clicked() {
            reply = Some(Reply::Accept);
        }
        if cancel && ui.button("取消").clicked() {
            reply = Some(Reply::Cancel);
        }
        if prompt.repeated && ui.button("不再顯示此頁的對話框").clicked() {
            reply = Some(Reply::Silence);
        }
    });
    if reply.is_none() {
        // Focused buttons already treat Enter as a click.
        let typing = FIELDS
            .iter()
            .any(|key| ui.memory(|m| m.has_focus(Id::unique(*key))));
        let idle = ui.memory(|m| m.focused().is_none());
        ui.input(|i| {
            if i.key_pressed(Key::Escape) {
                reply = Some(Reply::Cancel);
            } else if (typing || idle || !fresh && matches!(prompt.kind, Kind::Auth { .. }))
                && i.key_pressed(Key::Enter)
            {
                reply = Some(Reply::Accept);
            }
        });
    }
    reply.map(Action::Answer)
}

fn picker(
    ui: &mut Ui,
    pal: &Palette,
    select: &mut SelectElement,
    highlight: &mut Option<usize>,
    fresh: &mut bool,
    page: Rect,
    scale: f32,
) -> Option<Reply> {
    // Group headings carry no option ID.
    let mut rows: Vec<(Option<usize>, String, bool)> = Vec::new();
    for entry in select.options() {
        match entry {
            SelectElementOptionOrOptgroup::Option(o) => {
                rows.push((Some(o.id), o.label.clone(), o.is_disabled));
            }
            SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                rows.push((None, label.clone(), true));
                rows.extend(
                    options
                        .iter()
                        .map(|o| (Some(o.id), format!("　{}", o.label), o.is_disabled)),
                );
            }
        }
    }
    let multiple = select.allow_select_multiple();
    let mut chosen = select.selected_options();
    let opened = std::mem::take(fresh);
    if opened {
        *highlight = chosen.first().copied();
    }
    let at = select.position();
    let anchor = Rect::from_min_max(
        page.min + vec2(at.min.x as f32, at.min.y as f32) / scale,
        page.min + vec2(at.max.x as f32, at.max.y as f32) / scale,
    );
    let footer = if multiple { 38. } else { 0. };
    let below = page.bottom() - anchor.bottom() - 6.;
    let above = anchor.top() - page.top() - 6.;
    let wanted = (rows.len().max(1) as f32 * ROW + 12. + footer).min(360.);
    let down = below >= wanted || below >= above;
    let height = wanted
        .min(if down { below } else { above })
        .max(ROW + 12. + footer);
    let width = anchor
        .width()
        .clamp(160., 420.)
        .min((page.width() - 8.).max(80.));
    let x = anchor
        .left()
        .min(page.right() - width - 4.)
        .max(page.left() + 4.);
    let y = if down {
        anchor.bottom() + 2.
    } else {
        anchor.top() - height - 2.
    };
    let y = y.min(page.bottom() - height).max(page.top());
    let panel = Rect::from_min_size(pos2(x, y), vec2(width, height));

    let (step, enter, close) = ui.input(|i| {
        let step =
            i32::from(i.key_pressed(Key::ArrowDown)) - i32::from(i.key_pressed(Key::ArrowUp));
        let outside =
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p));
        (
            step,
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape) || outside,
        )
    });
    if close {
        return Some(Reply::Cancel);
    }
    let enabled: Vec<usize> = rows
        .iter()
        .filter_map(|(id, _, disabled)| id.filter(|_| !disabled))
        .collect();
    if step != 0 && !enabled.is_empty() {
        let current = highlight.and_then(|h| enabled.iter().position(|id| *id == h));
        let next = match current {
            Some(i) => (i as i32 + step).clamp(0, enabled.len() as i32 - 1) as usize,
            None if step > 0 => 0,
            None => enabled.len() - 1,
        };
        *highlight = Some(enabled[next]);
    }
    let mut picked = highlight.filter(|id| enter && enabled.contains(id));

    pal.pane(ui.painter(), panel, 10, pal.panel);
    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(6.)));
    list.visuals_mut().override_text_color = Some(pal.ink);
    let mut reply = None;
    egui::ScrollArea::vertical()
        .max_height(height - 12. - footer)
        .show_rows(&mut list, ROW, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (id, label, disabled) in &rows[range] {
                let (r, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let on = id.is_some_and(|id| chosen.contains(&id));
                if !disabled && (response.hovered() || *highlight == *id) {
                    ui.painter().rect_filled(r, 6, pal.hover);
                }
                let color = if *disabled { pal.muted } else { pal.ink };
                if on {
                    let at = r.left_center() + vec2(12., 0.);
                    icons::draw(ui.painter(), at, Icon::Check, pal.ink, false);
                }
                let text = Rect::from_min_max(r.min + vec2(26., 0.), r.max - vec2(8., 0.));
                pal.label(ui, text, label, 14., color);
                if response.clicked() && !disabled {
                    picked = *id;
                }
            }
        });
    if multiple {
        if list.button("完成").clicked() {
            reply = Some(Reply::Cancel);
        }
        if let Some(id) = picked {
            if let Some(i) = chosen.iter().position(|c| *c == id) {
                chosen.remove(i);
            } else {
                chosen.push(id);
            }
            select.select(chosen);
        }
    } else if let Some(id) = picked {
        reply = Some(Reply::Pick(id));
    }
    reply
}
