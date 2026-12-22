use super::{chrome_overlay::Action, glass::Palette, icons::Icon, layout::Viewport};
use egui::{Color32, Id, Rect, Sense, Ui, pos2, vec2};
use winit::dpi::PhysicalSize;

#[derive(Clone, Copy)]
pub struct PaneLayout {
    pub full: Viewport,
    pub left: Viewport,
    pub right: Viewport,
    pub peek: bool,
}
impl PaneLayout {
    pub fn new(full: Viewport, scale: f32, ratio: f32, peek: bool) -> Self {
        let w = full.size.width;
        let h = full.size.height;
        let px = |n: f32| (n * scale).round() as u32;
        let gap = px(9.).min(w / 4);
        let header = px(38.).min(h / 3);
        let (mut left, mut right) = (full, full);
        if peek {
            let dx = w / 11;
            let dy = h / 10;
            right.x += dx;
            right.y += dy;
            right.size = PhysicalSize::new(w - 2 * dx, h - 2 * dy);
        } else {
            let a = ((w - gap) as f32 * ratio.clamp(0.28, 0.72)).round() as u32;
            left.size.width = a.max(1);
            right.x += a + gap;
            right.size.width = (w - gap - a).max(1);
        }
        right.y += header;
        right.size.height = (right.size.height - header).max(1);
        Self {
            full,
            left,
            right,
            peek,
        }
    }
    pub(super) fn draw(&self, ui: &Ui, pal: &Palette, title: &str, scale: f32) -> Option<Action> {
        let p = ui.painter();
        let r = self.right.logical(scale);
        let page = self.full.logical(scale);
        let head = Rect::from_min_max(r.left_top() - vec2(0., 38.), r.right_top());
        let mut action = None;
        if self.peek {
            let panel = head.union(r);
            let outer = ui.max_rect();
            for area in [
                Rect::from_min_max(outer.min, pos2(outer.right(), panel.top())),
                Rect::from_min_max(pos2(outer.left(), panel.bottom()), outer.max),
                Rect::from_min_max(pos2(outer.left(), panel.top()), panel.left_bottom()),
                Rect::from_min_max(panel.right_top(), pos2(outer.right(), panel.bottom())),
            ] {
                p.rect_filled(area, 0, Color32::from_black_alpha(128));
            }
            if ui.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|pt| !panel.contains(pt))
            }) {
                return Some(Action::EndPane);
            }
        } else {
            let gap = Rect::from_min_max(
                self.left.logical(scale).right_top(),
                head.left_bottom() + vec2(0., r.height()),
            );
            p.rect_filled(gap, 0, pal.start);
            p.rect_filled(
                Rect::from_center_size(gap.center(), vec2(3., 44.)),
                2,
                pal.muted,
            );
            let drag = ui
                .interact(gap, Id::unique("split-grip"), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if drag.dragged()
                && let Some(pt) = drag.interact_pointer_pos()
            {
                action = Some(Action::Ratio(
                    ((pt.x - page.left()) / page.width()).clamp(0.28, 0.72),
                ));
            }
        }
        p.rect_filled(head, 0, pal.start);
        p.rect_stroke(
            head.union(r),
            4,
            egui::Stroke::new(1., pal.hover),
            egui::StrokeKind::Inside,
        );
        pal.label(
            ui,
            Rect::from_min_max(head.min + vec2(10., 0.), head.max - vec2(70., 0.)),
            title,
            13.,
            pal.ink,
        );
        if pal.button(
            ui,
            head.right_center() - vec2(51., 0.),
            Icon::Expand,
            "在獨立分頁開啟網址",
            true,
            false,
        ) {
            action = Some(Action::Promote);
        }
        if pal.button(
            ui,
            head.right_center() - vec2(18., 0.),
            Icon::Close,
            "關閉第二頁面  Esc",
            true,
            false,
        ) {
            action = Some(Action::EndPane);
        }
        action
    }
}
#[test]
fn split_bounds() {
    let full = Viewport {
        x: 240,
        y: 42,
        size: PhysicalSize::new(953, 751),
    };
    for ratio in [0.1, 0.5, 0.9] {
        let plan = PaneLayout::new(full, 1.25, ratio, false);
        assert!(plan.left.x + plan.left.size.width < plan.right.x);
        assert_eq!(plan.right.x + plan.right.size.width, 1193);
        assert_eq!(plan.right.y + plan.right.size.height, 793);
    }
}
