use super::{
    chrome_overlay::{Action, Dialog},
    glass::Palette,
    icons::{self, Icon},
    layout::Layout,
};
use crate::browser::tab_manager::Tabs;
use crate::engine::dark;
use egui::{Align2, Color32 as Color, FontId, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use url::Url;
fn menu(
    ui: &mut Ui,
    anchor: egui::Pos2,
    pal: &Palette,
    layout: &Layout,
    tabs: &Tabs,
) -> Option<Action> {
    let mut rows = vec![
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
        (
            Icon::Star,
            "管理書籤",
            "Ctrl+Shift+O",
            Action::Section(super::settings::BOOKMARKS),
        ),
        (Icon::History, "歷史紀錄", "Ctrl+H", Action::History),
        (Icon::Download, "下載管理", "Ctrl+J", Action::Downloads),
        (Icon::Print, "列印", "Ctrl+P", Action::Print),
        (Icon::Books, "切換工作空間", "Ctrl+Shift+S", Action::Spaces),
        (Icon::Profile, "切換使用者", "", Action::Users),
        (Icon::Settings, "設定", "Ctrl+,", Action::Center),
    ];
    let site = tabs.current();
    // Private windows leave nothing behind.
    if !site.home
        && !site.settings
        && !site.native()
        && matches!(site.url.scheme(), "http" | "https" | "file")
        && !crate::browser::private::on()
    {
        rows.insert(8, (Icon::Report, "回報網站問題", "", Action::Report));
    }
    if tabs.filter.enabled.get()
        && !site.home
        && matches!(site.url.scheme(), "http" | "https")
        && let Some(host) = site.url.host_str()
    {
        rows.insert(
            8,
            (
                Icon::Shield,
                if tabs.filter.excepted(&site.url) {
                    "恢復攔截此網站的廣告"
                } else {
                    "不攔截此網站的廣告"
                },
                "",
                Action::AllowAds(host.into()),
            ),
        );
    }
    if dark::mode(&tabs.db) == dark::Mode::All
        && pal.dark
        && !site.home
        && matches!(site.url.scheme(), "http" | "https")
        && let Some(host) = site.url.host_str()
    {
        let label = if dark::light_sites(&tabs.db).contains(host) {
            "此網站也使用深色"
        } else {
            "此網站維持原色"
        };
        rows.insert(
            8,
            (Icon::Palette, label, "", Action::LightSite(host.into())),
        );
    }
    #[cfg(windows)]
    if !site.home && !site.settings && !site.native() && site.url.scheme() != "about" {
        let label = if tabs.translated {
            "顯示原文"
        } else {
            "翻譯此網頁"
        };
        rows.insert(8, (Icon::Translate, label, "", Action::Translate));
    }
    let split = 8;
    // Low windows show every row too.
    let tall = ((ui.max_rect().height() - 32.) / rows.len() as f32).clamp(24., 36.);
    let size = vec2(270., rows.len() as f32 * tall + 24.);
    let panel = Rect::from_min_size(anchor.min(ui.max_rect().max - size), size);
    let p = ui.painter();
    pal.pane(p, panel, 12, pal.panel);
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
        let gap = if i >= split { 8. } else { 0. };
        let rect = Rect::from_min_size(
            panel.min + vec2(8., 8. + i as f32 * tall + gap),
            vec2(254., tall),
        );
        if i == split {
            p.hline(
                rect.left() + 6. ..=rect.right() - 6.,
                rect.top() - 4.,
                Stroke::new(1., pal.line),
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
                    pal.well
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
    layout: &Layout,
    history: &[(Url, String)],
    suggestions: usize,
    tabs: &Tabs,
) -> (Option<Action>, Option<Rect>) {
    if let Dialog::Menu(anchor) = dialog {
        return (menu(ui, anchor, pal, layout, tabs), None);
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
        (h - 120.).clamp(280., 460.)
    };
    let fade = ui
        .ctx()
        .animate_bool_with_time(Id::unique("dialog"), true, 0.14);
    p.rect_filled(full, 0, Color::from_black_alpha((95. * fade) as u8));
    let panel = Rect::from_center_size(
        pos2(w / 2., h * 0.43 + 6. * (1. - fade)),
        vec2(width, height),
    );
    pal.pane(&p, panel, 16, pal.panel);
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
        p.text(
            pos2(x + 22., y + 28.),
            Align2::LEFT_CENTER,
            "歷史紀錄",
            super::glass::strong(18.),
            pal.ink,
        );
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
        let all = Rect::from_min_size(panel.right_top() + vec2(-150., 13.), vec2(104., 30.));
        let button = egui::Button::new("管理紀錄…");
        if ui.place(all, button).clicked() {
            action = Some(Action::Section(super::settings::HISTORY));
        }
        if history.is_empty() {
            text(22., 75., "尚無瀏覽紀錄", 14., pal.muted);
        }
        let area = Rect::from_min_max(panel.min + vec2(16., 54.), panel.max - vec2(16., 16.));
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical().show(&mut list, |ui| {
            for (url, title) in history {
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
    } else {
        let r = Rect::from_min_size(panel.min + vec2(13., 13.), vec2(width - 26., 48.));
        p.rect_filled(r, 10, pal.well);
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
