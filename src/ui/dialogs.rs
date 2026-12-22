use super::{
    chrome_overlay::{Action, Dialog},
    glass::Palette,
    icons::{self, Icon},
    layout::{Layout, Theme},
};
use egui::{Align2, Color32 as Color, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use url::Url;
fn menu(ui: &mut Ui, anchor: egui::Pos2, pal: &Palette, layout: &Layout) -> Option<Action> {
    let rows = [
        (Icon::Search, "快速搜尋", "Ctrl+K", Action::Search),
        (
            Icon::Layout,
            if layout.horizontal {
                "改用垂直頁籤"
            } else {
                "改用橫向頁籤"
            },
            "Ctrl+Shift+L",
            Action::Switch,
        ),
        (
            Icon::Expand,
            "切換沉浸模式",
            "Ctrl+Shift+F",
            Action::Immersive,
        ),
        (
            Icon::Private,
            "新增無痕視窗",
            "Ctrl+Shift+N",
            Action::Private,
        ),
        (Icon::Books, "歷史紀錄", "Ctrl+H", Action::History),
        (Icon::Download, "下載管理", "Ctrl+J", Action::Downloads),
        (Icon::Print, "列印", "Ctrl+P", Action::Print),
        (Icon::Settings, "設定中心", "", Action::Center),
        (
            Icon::Profile,
            "切換工作空間",
            "Ctrl+Shift+S",
            Action::Spaces,
        ),
    ];
    let size = vec2(258., 348.);
    let panel = Rect::from_min_size(anchor.min(ui.max_rect().max - size), size);
    let p = ui.painter();
    pal.pane(p, panel, 14, pal.start);
    if ui.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || (i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pt| !panel.contains(pt)))
    }) {
        return Some(Action::Dismiss);
    }
    let mut chosen = None;
    for (i, (icon, label, hint, command)) in rows.into_iter().enumerate() {
        let gap = if i >= 7 { 8. } else { 0. };
        let rect = Rect::from_min_size(
            panel.min + vec2(8., 8. + i as f32 * 36. + gap),
            vec2(242., 36.),
        );
        if i == 7 {
            p.hline(
                rect.left() + 6. ..=rect.right() - 6.,
                rect.top() - 4.,
                Stroke::new(1., pal.hover),
            );
        }
        let response = ui
            .interact(rect, Id::unique(("menu", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.hovered() || response.has_focus() {
            p.rect_filled(
                rect,
                8,
                if response.is_pointer_button_down_on() {
                    pal.card
                } else {
                    pal.hover
                },
            );
        }
        icons::draw(p, rect.left_center() + vec2(18., 0.), icon, pal.ink, false);
        p.text(
            rect.left_center() + vec2(39., 0.),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.),
            pal.ink,
        );
        p.text(
            rect.right_center() - vec2(10., 0.),
            Align2::RIGHT_CENTER,
            hint,
            FontId::proportional(12.),
            pal.muted,
        );
        if response.clicked() {
            chosen = Some(command);
        }
    }
    chosen
}

pub(super) fn show(
    ui: &mut Ui,
    dialog: Dialog,
    pal: &Palette,
    layout: &mut Layout,
    bookmarks: &[(Url, String)],
    suggestions: usize,
) -> (Option<Action>, Option<Rect>) {
    if let Dialog::Menu(anchor) = dialog {
        return (menu(ui, anchor, pal, layout), None);
    }
    let mut action = None;
    let mut input = None;
    let search = dialog == Dialog::Search;
    let full = ui.max_rect();
    let (w, h) = (full.width(), full.height());
    let p = ui.painter().clone();

    let width = (w - 64.).min(580.);
    let height = if search {
        112. + suggestions as f32 * 32.
    } else {
        280.
    };
    let fade = ui
        .ctx()
        .animate_bool_with_time(Id::unique("dialog"), true, 0.14);
    p.rect_filled(full, 0, Color::from_black_alpha((95. * fade) as u8));
    let panel = Rect::from_center_size(
        pos2(w / 2., h * 0.43 + 6. * (1. - fade)),
        vec2(width, height),
    );
    pal.pane(&p, panel, 16, pal.start);
    let x = panel.left();
    let y = panel.top();
    let text = |dx, dy, txt: &str, px, color| {
        p.text(
            pos2(x + dx, y + dy),
            Align2::LEFT_CENTER,
            txt,
            FontId::proportional(px),
            color,
        );
    };
    if ui.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || (i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pt| !panel.contains(pt)))
    }) {
        action = Some(Action::Dismiss);
    }
    if dialog == Dialog::History {
        text(22., 28., "歷史紀錄", 18., pal.ink);
        if pal.button(
            ui,
            pos2(panel.right() - 25., y + 28.),
            Icon::Close,
            "關閉歷史紀錄",
            true,
            false,
        ) {
            action = Some(Action::Dismiss);
        }
        if bookmarks.is_empty() {
            text(22., 75., "尚無瀏覽紀錄", 14., pal.muted);
        }
        let area = Rect::from_min_max(panel.min + vec2(16., 54.), panel.max - vec2(16., 16.));
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical().show(&mut list, |ui| {
            for (url, title) in bookmarks {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(r, 6, pal.hover);
                }
                pal.label(
                    ui,
                    r.shrink2(vec2(6., 0.)),
                    &format!("{}   ·   {}", title, url),
                    14.,
                    pal.ink,
                );
                if resp.on_hover_text(url.as_str()).clicked() {
                    action = Some(Action::Go(url.clone()));
                }
            }
        });
    } else if dialog == Dialog::Settings {
        text(22., 28., "外觀設定", 18., pal.ink);
        if pal.button(
            ui,
            pos2(panel.right() - 25., y + 28.),
            Icon::Close,
            "關閉設定",
            true,
            false,
        ) {
            action = Some(Action::Dismiss);
        }
        let cell = (width - 40.) / 4.;
        for (i, (theme, name, tint)) in [
            (Theme::Dark, "石墨灰", 35),
            (Theme::Light, "珍珠白", 237),
            (Theme::Obsidian, "曜石黑", 13),
            (Theme::System, "跟隨系統", 126),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(
                pos2(x + 20. + cell * i as f32, y + 58.),
                vec2(cell - 5., 65.),
            );
            let response = ui
                .interact(r, Id::unique(("theme", i)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                layout.theme = theme;
            }
            let selected = theme == layout.theme;
            p.rect_filled(
                r,
                10,
                if selected || response.hovered() {
                    pal.hover
                } else {
                    pal.end
                },
            );
            p.rect_stroke(
                r,
                10,
                Stroke::new(
                    1.,
                    if selected || response.has_focus() {
                        pal.ink
                    } else {
                        pal.hover
                    },
                ),
                StrokeKind::Inside,
            );
            p.circle_filled(r.center() - vec2(0., 11.), 10., Color::from_gray(tint));
            if selected {
                icons::draw(
                    &p,
                    r.center() - vec2(0., 11.),
                    Icon::Check,
                    if tint > 155 {
                        Color::BLACK
                    } else {
                        Color::WHITE
                    },
                    true,
                );
            }
            p.circle_stroke(r.center() - vec2(0., 11.), 10., Stroke::new(1., pal.muted));
            p.text(
                r.center() + vec2(0., 14.),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(13.),
                pal.ink,
            );
        }
        for (i, (label, value)) in [
            ("網站圖示保留原色", &mut layout.color_icons),
            ("Ctrl + L 開啟浮動搜尋框", &mut layout.spotlight),
        ]
        .into_iter()
        .enumerate()
        {
            let row = Rect::from_min_size(
                pos2(x + 22., y + 139. + i as f32 * 41.),
                vec2(width - 44., 38.),
            );
            let resp = ui
                .interact(row, Id::unique(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                *value = !*value;
            }
            if resp.hovered() || resp.has_focus() {
                p.rect_filled(row, 7, pal.hover);
            }
            pal.label(ui, row, label, 14., pal.ink);
            let c = row.right_center() - vec2(22., 0.);
            p.rect_filled(
                Rect::from_center_size(c, vec2(36., 20.)),
                10,
                if *value {
                    pal.ink
                } else {
                    pal.muted.gamma_multiply(0.4)
                },
            );
            p.circle_filled(
                c + vec2(if *value { 8. } else { -8. }, 0.),
                7.,
                if *value { pal.start } else { pal.ink },
            );
        }
        text(
            22.,
            248.,
            "切換排列  Ctrl+Shift+L      沉浸模式  Ctrl+Shift+F",
            13.,
            pal.muted,
        );
    } else {
        let r = Rect::from_min_size(panel.min + vec2(13., 13.), vec2(width - 26., 48.));
        pal.pane(&p, r, 10, pal.card);
        icons::draw(
            &p,
            r.left_center() + vec2(24., 0.),
            Icon::Search,
            pal.ink,
            false,
        );
        input = Some(r.shrink2(vec2(44., 13.)));
        text(width - 54., 37., "Esc", 12., pal.muted);
        text(
            22.,
            85.,
            "↑ ↓  選擇分頁、書籤或歷史紀錄　·　Enter  前往",
            13.,
            pal.muted,
        );
    }
    (action, input)
}
