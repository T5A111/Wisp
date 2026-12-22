use super::{
    chrome_overlay::Action,
    glass::Palette,
    icons::{self, Icon},
};
use crate::browser::tab_manager::Tabs;
use egui::{Id, Rect, Sense, Ui, pos2, vec2};

/// The distance from one tab to the next in the sidebar.
pub(super) const STEP: f32 = 39.;

pub(super) fn strip(
    ui: &Ui,
    pal: &Palette,
    tabs: &Tabs,
    home: &super::home::Home,
    area: Rect,
    horizontal: bool,
) -> Option<Action> {
    let p = ui.painter();
    let mut action = None;
    let rows = tabs.visible();
    let count = rows.len();
    let rail = !horizontal && area.width() < 60.;
    let available = if horizontal {
        area.width()
    } else {
        area.height()
    };
    let arrows = horizontal && count as f32 * 124. + 36. > available;
    let available = if arrows { available - 68. } else { available };
    let capacity = if horizontal {
        ((available - 36.) / 124.) as usize
    } else {
        ((available - 36.) / STEP) as usize
    }
    .max(1);
    let visible = count.min(capacity);
    let step = if horizontal {
        ((available - 36.) / visible as f32).min(242.)
    } else {
        STEP
    };
    let active = rows
        .iter()
        .position(|t| t.id == tabs.active)
        .unwrap_or_default();
    let start = active.saturating_sub(visible / 2).min(count - visible);
    let origin = |i: usize| {
        area.min
            + if horizontal {
                vec2(step * i as f32, 0.)
            } else {
                vec2(0., step * i as f32)
            }
    };
    let drag_id = Id::unique("drag-tab");
    let mut drop_target = None;
    for (i, t) in rows.iter().skip(start).take(visible).enumerate() {
        let r = Rect::from_min_size(
            origin(i),
            if horizontal {
                vec2(step - 4., area.height())
            } else {
                vec2(area.width(), STEP - 3.)
            },
        );
        let selected = t.id == tabs.active;
        // Silencing stays visible, so that nobody looks for a missing sound.
        let noisy = t.audible || t.muted;
        let mut hit = r;
        if !rail {
            hit.max.x -= if noisy { 60. } else { 32. };
        }
        let response = ui.interact(
            hit,
            Id::unique(("tab", horizontal, rail, t.id)),
            Sense::click_and_drag(),
        );
        if selected {
            pal.flat(p, r, 8, pal.card);
        } else if response.hovered() || response.has_focus() {
            p.rect_filled(r, 8, pal.hover);
        }
        let c = if rail {
            r.center()
        } else {
            r.left_center() + vec2(21., 0.)
        };
        let color = if t.live().is_none() || !selected {
            pal.muted
        } else {
            pal.ink
        };
        if let Some(icon) = t.icon.as_ref().or_else(|| home.cached_icon(&t.url)) {
            if let Some(bg) = icon.backing(pal.ink) {
                p.rect_filled(Rect::from_center_size(c, vec2(19., 19.)), 4, bg);
            }
            p.image(
                icon.texture.id(),
                Rect::from_center_size(c, vec2(16., 16.)),
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                if t.live().is_some() {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::from_white_alpha(160)
                },
            );
        } else {
            icons::draw_scaled(
                p,
                c,
                if t.settings {
                    Icon::Settings
                } else if t.home {
                    Icon::Logo
                } else {
                    Icon::Globe
                },
                color,
                false,
                if t.home && !t.settings { 0.9 } else { 1. },
            );
        }
        if t.live().is_none() || t.pinned {
            let corner = c + vec2(7., 6.);
            p.circle_filled(corner, 6., if selected { pal.card } else { pal.start });
            icons::draw_scaled(
                p,
                corner,
                if t.live().is_none() {
                    Icon::Sleep
                } else {
                    Icon::Pin
                },
                pal.ink,
                false,
                0.66,
            );
        }
        if rail && noisy {
            let corner = c + vec2(8., -7.);
            p.circle_filled(corner, 7., if selected { pal.card } else { pal.start });
            let icon = if t.muted { Icon::Mute } else { Icon::Sound };
            icons::draw_scaled(p, corner, icon, pal.ink, false, 0.66);
        }
        if !rail {
            let title = if t.folder.is_empty() {
                t.title.clone()
            } else if tabs.collapsed[tabs.space].contains(&t.folder) {
                format!(
                    "▸ {} ({})",
                    t.folder,
                    tabs.local().filter(|a| a.folder == t.folder).count()
                )
            } else {
                format!("{}  /  {}", t.folder, t.title)
            };
            pal.label(
                ui,
                Rect::from_min_max(r.min + vec2(37., 0.), hit.max),
                &title,
                13.5,
                color,
            );
            if noisy {
                let at = r.right_center() - vec2(44., 0.);
                let place = Rect::from_center_size(at, vec2(26., 32.));
                let button = ui.interact(place, Id::unique(("tab-sound", t.id)), Sense::click());
                let (icon, label) = if t.muted {
                    (Icon::Mute, "取消靜音  Ctrl+Shift+M")
                } else {
                    (Icon::Sound, "將分頁靜音  Ctrl+Shift+M")
                };
                if pal.paint_button(ui, button.on_hover_text(label), icon, true, false) {
                    action = Some(Action::Mute(t.id));
                }
            }
            if pal.tab_close(ui, r, t.id) {
                action = Some(Action::CloseTab(t.id));
            }
        }
        if response.clicked() {
            action = Some(if tabs.collapsed[tabs.space].contains(&t.folder) {
                Action::Fold(t.folder.clone())
            } else {
                Action::Select(t.id)
            });
        }
        if response.middle_clicked() {
            action = Some(Action::CloseTab(t.id));
        }
        if response.secondary_clicked() {
            action = Some(Action::TabMenu(
                t.id,
                response.interact_pointer_pos().unwrap_or(c),
            ));
        }
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(drag_id, t.id));
        }
        if ui.is_enabled()
            && ui.input(|i| i.pointer.hover_pos().is_some_and(|pt| r.contains(pt)))
            && let Some(src) = ui.data(|d| d.get_temp::<u64>(drag_id))
            && src != t.id
        {
            p.rect_stroke(
                r,
                8,
                egui::Stroke::new(1.5, pal.ink),
                egui::StrokeKind::Inside,
            );
            drop_target = Some((src, t.id));
        }
        response.on_hover_text(format!("{}\n右鍵選單 · 拖曳排序 · 中鍵關閉", t.title));
    }
    if ui.input(|i| i.pointer.any_released()) {
        ui.data_mut(|d| d.remove::<u64>(drag_id));
        if let Some((src, dst)) = drop_target {
            action = Some(Action::Reorder(src, dst));
        }
    }
    let end = origin(visible);
    let plus = if horizontal {
        end + vec2(16., area.height() / 2.)
    } else {
        pos2(area.center().x, end.y + 16.)
    };
    if pal.button(ui, plus, Icon::Plus, "新增分頁  Ctrl+T", true, false) {
        action = Some(Action::New);
    }
    if arrows {
        for (x, icon, label, dir) in [
            (36., Icon::Fold, "上一個分頁  Ctrl+Shift+Tab", -1),
            (70., Icon::Unfold, "下一個分頁  Ctrl+Tab", 1),
        ] {
            if pal.button(ui, plus + vec2(x, 0.), icon, label, true, false) {
                action = Some(Action::Select(tabs.relative(dir)));
            }
        }
    }
    if ui.is_enabled() && visible < count {
        let delta = ui.input(|i| {
            if i.pointer.hover_pos().is_some_and(|pt| area.contains(pt)) {
                i.raw
                    .events
                    .iter()
                    .find_map(|e| {
                        if let egui::Event::MouseWheel { delta, .. } = e {
                            Some(delta.y + delta.x)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0.)
            } else {
                0.
            }
        });
        if delta != 0. {
            action = Some(Action::Select(tabs.relative(if delta < 0. {
                1
            } else {
                -1
            })));
        }
    }
    action
}

pub(super) fn menu(
    ui: &mut Ui,
    pal: &Palette,
    tabs: &Tabs,
    id: u64,
    at: egui::Pos2,
) -> Option<Action> {
    let Some(t) = tabs.items.iter().find(|t| t.id == id) else {
        return Some(Action::Dismiss);
    };
    let mut rows = vec![
        ("新增分頁".into(), Action::New),
        ("複製分頁".into(), Action::Duplicate(id)),
        ("複製網址".into(), Action::CopyUrl(id)),
        (
            if t.pinned {
                "取消釘選"
            } else {
                "釘選分頁"
            }
            .into(),
            Action::Pin(id),
        ),
        (
            if t.muted {
                "取消靜音"
            } else {
                "將分頁靜音"
            }
            .into(),
            Action::Mute(id),
        ),
        (
            "建立資料夾…".into(),
            Action::NameFolder(id, false, String::new()),
        ),
    ];
    if !t.folder.is_empty() {
        rows.push((
            if tabs.collapsed[tabs.space].contains(&t.folder) {
                "展開資料夾"
            } else {
                "收合資料夾"
            }
            .into(),
            Action::Fold(t.folder.clone()),
        ));
        rows.push((
            "重新命名資料夾…".into(),
            Action::NameFolder(id, true, t.folder.clone()),
        ));
        rows.push(("移出資料夾".into(), Action::Group(id, String::new(), false)));
    }
    let mut folders = std::collections::BTreeSet::new();
    for other in tabs.local() {
        if !other.folder.is_empty() && other.folder != t.folder && folders.insert(&other.folder) {
            rows.push((
                format!("移至　{}", other.folder),
                Action::Group(id, other.folder.clone(), false),
            ));
        }
    }
    if !t.home && !tabs.current().home {
        rows.insert(
            1,
            ("在右側開啟副本".into(), Action::Pane(t.url.clone(), false)),
        );
        rows.insert(2, ("快速預覽".into(), Action::Pane(t.url.clone(), true)));
    }
    for (i, label) in crate::browser::tab_manager::SPACES.iter().enumerate() {
        if i != tabs.space {
            rows.push((format!("移到{label}空間"), Action::MoveSpace(id, i)));
        }
    }
    if !tabs.closed.is_empty() {
        rows.push(("復原關閉分頁".into(), Action::Undo));
    }
    rows.push(("關閉分頁".into(), Action::CloseTab(id)));
    choices(ui, pal, at, rows)
}
pub(super) fn choices(
    ui: &mut Ui,
    pal: &Palette,
    at: egui::Pos2,
    rows: Vec<(String, Action)>,
) -> Option<Action> {
    let size = vec2(
        218.,
        (rows.len() as f32 * 34. + 16.).min(ui.max_rect().height() - 16.),
    );
    let panel = Rect::from_min_size(
        at.min(ui.max_rect().max - size - vec2(8., 8.))
            .max(pos2(8., 8.)),
        size,
    );
    if ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p))
    }) {
        return Some(Action::Dismiss);
    }
    pal.pane(ui.painter(), panel, 12, pal.panel);
    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(8.)));
    let mut out = None;
    egui::ScrollArea::vertical().show(&mut list, |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        for (label, a) in rows {
            let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
            if res.hovered() || res.has_focus() {
                ui.painter().rect_filled(r, 7, pal.hover);
            }
            pal.label(ui, r.shrink2(vec2(11., 0.)), &label, 14., pal.ink);
            if res.clicked() {
                out = Some(a);
            }
        }
    });
    out
}
pub(super) fn name(
    ui: &mut Ui,
    pal: &Palette,
    id: u64,
    rename: bool,
    value: &mut String,
) -> Option<Action> {
    let r = Rect::from_center_size(ui.max_rect().center(), vec2(364., 140.));
    pal.scrim(ui);
    pal.pane(ui.painter(), r, 14, pal.panel);
    pal.label(
        ui,
        Rect::from_min_size(r.min + vec2(20., 12.), vec2(302., 28.)),
        "資料夾名稱",
        16.,
        pal.ink,
    );
    let edit = ui.place(
        Rect::from_min_size(r.min + vec2(20., 48.), vec2(324., 28.)),
        egui::TextEdit::singleline(value)
            .char_limit(24)
            .desired_width(324.),
    );
    let submit = ui
        .place(
            Rect::from_min_size(r.min + vec2(256., 94.), vec2(88., 30.)),
            egui::Button::new("確定"),
        )
        .clicked()
        || ui.input(|i| i.key_pressed(egui::Key::Enter));
    if submit && !value.trim().is_empty() {
        return Some(Action::Group(id, value.trim().to_owned(), rename));
    }
    if pal.button(
        ui,
        r.right_top() + vec2(-24., 24.),
        Icon::Close,
        "取消命名",
        true,
        false,
    ) {
        return Some(Action::Dismiss);
    }
    edit.request_focus();
    None
}
