use super::icons::{self, Icon};
use egui::{Color32 as Color, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
pub(super) struct Palette {
    pub(super) start: Color,
    pub(super) end: Color,
    pub(super) ink: Color,
    pub(super) muted: Color,
    pub(super) accent: Color,
    pub(super) card: Color,
    pub(super) hover: Color,
}
impl Palette {
    pub(super) fn new(dark: bool, black: bool) -> Self {
        let g = Color::from_gray;
        if dark {
            Self {
                start: g(if black { 24 } else { 55 }),
                end: g(if black { 12 } else { 33 }),
                ink: g(245),
                muted: g(191),
                accent: g(255),
                card: g(if black { 42 } else { 72 }),
                hover: Color::from_white_alpha(24),
            }
        } else {
            Self {
                start: g(221),
                end: g(244),
                ink: g(31),
                muted: g(86),
                accent: g(12),
                card: g(253),
                hover: Color::from_black_alpha(18),
            }
        }
    }
    pub(super) fn pane(&self, p: &egui::Painter, r: Rect, radius: u8, fill: Color) {
        let dark = self.ink.r() > 128;
        for (d, a) in [(3., 5), (1.5, 10), (0.5, 16)] {
            p.rect_filled(
                r.translate(vec2(0., 1.)).expand(d),
                radius + 2,
                Color::from_black_alpha(a),
            );
        }
        p.rect_filled(r, radius, fill);
        p.rect_stroke(
            r,
            radius,
            Stroke::new(
                1.,
                if dark {
                    Color::from_white_alpha(22)
                } else {
                    Color::from_black_alpha(14)
                },
            ),
            StrokeKind::Inside,
        );
        p.hline(
            (r.left() + radius as f32)..=(r.right() - radius as f32),
            r.top() + 0.5,
            Stroke::new(1., Color::from_white_alpha(if dark { 22 } else { 100 })),
        );
    }
    pub(super) fn button(
        &self,
        ui: &Ui,
        c: Pos2,
        icon: Icon,
        label: &str,
        enabled: bool,
        active: bool,
    ) -> bool {
        let r = Rect::from_center_size(c, vec2(32., 32.));
        let response = ui
            .interact(r, Id::unique(label), Sense::click())
            .on_hover_text(label);
        self.paint_button(ui, response, icon, enabled, active)
    }
    pub(super) fn tab_close(&self, ui: &Ui, tab: Rect, id: u64) -> bool {
        let r = Rect::from_center_size(tab.right_center() - vec2(16., 0.), vec2(32., 32.));
        // Keep the target in the keyboard focus order while the glyph is hidden.
        let response = ui.interact(r, Id::unique(("tab-close", id)), Sense::click());
        if ui.rect_contains_pointer(tab) || response.has_focus() {
            return self.paint_button(
                ui,
                response.on_hover_text("關閉分頁  Ctrl+W"),
                Icon::Close,
                true,
                false,
            );
        }
        response.clicked()
    }
    fn paint_button(
        &self,
        ui: &Ui,
        response: egui::Response,
        icon: Icon,
        enabled: bool,
        active: bool,
    ) -> bool {
        let r = response.rect;
        let c = r.center();
        let t = ui
            .ctx()
            .animate_bool_with_time(response.id, response.hovered() && enabled, 0.12);
        let pressed = enabled && response.is_pointer_button_down_on();
        let press = ui
            .ctx()
            .animate_bool_with_time(response.id.with("press"), pressed, 0.12);
        if pressed {
            ui.painter()
                .rect_filled(r.shrink(1.), 8, self.hover.gamma_multiply(1.7));
        } else if t > 0. {
            ui.painter().rect_filled(r, 8, self.hover.gamma_multiply(t));
        }
        if response.has_focus() && enabled {
            ui.painter()
                .rect_stroke(r, 7, Stroke::new(1., self.ink), StrokeKind::Inside);
        }
        let color = if !enabled {
            self.muted.gamma_multiply(0.42)
        } else if active {
            self.accent
        } else {
            self.ink.lerp_to_gamma(self.start, 0.12 * (1. - t))
        };
        icons::draw_scaled(ui.painter(), c, icon, color, active, 1. - 0.06 * press);
        enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
    }
    pub(super) fn label(&self, ui: &Ui, r: Rect, text: &str, px: f32, color: Color) {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            FontId::proportional(px),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
        let galley = ui.painter().layout_job(job);
        let origin = r.left_center() - vec2(0., galley.size().y * 0.5);
        ui.painter().with_clip_rect(r).galley(origin, galley, color);
    }
    pub(super) fn background(&self, ui: &Ui, page: Rect) {
        let p = ui.painter();
        let full = ui.max_rect();
        let mut mesh = egui::Mesh::default();
        for r in [
            Rect::from_min_max(full.min, pos2(full.right(), page.top())),
            Rect::from_min_max(pos2(0., page.top()), pos2(page.left(), full.bottom())),
            Rect::from_min_max(page.right_top(), full.max),
            Rect::from_min_max(page.left_bottom(), pos2(page.right(), full.bottom())),
        ] {
            let i = mesh.vertices.len() as u32;
            for v in [
                r.left_top(),
                r.right_top(),
                r.left_bottom(),
                r.right_bottom(),
            ] {
                mesh.colored_vertex(v, self.start.lerp_to_gamma(self.end, v.y / full.height()));
            }
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i + 2, i + 1, i + 3);
        }
        // Interpolate premultiplied alpha over one physical pixel around the
        // arc. The opaque edge extends half a pixel onto the matching chrome.
        let radius = 12_f32.min(page.width() * 0.5).min(page.height() * 0.5);
        let half = (0.5 / ui.ctx().pixels_per_point()).min(radius);
        let arc = std::array::from_fn::<_, 17, _>(|i| {
            let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_2 / 16.).sin_cos();
            vec2(cos, sin)
        });
        for (corner, sx, sy) in [
            (page.left_top(), 1., 1.),
            (page.right_top(), -1., 1.),
            (page.left_bottom(), 1., -1.),
            (page.right_bottom(), -1., -1.),
        ] {
            let tint = |v: Pos2| self.start.lerp_to_gamma(self.end, v.y / full.height());
            let center = corner + vec2(sx, sy) * radius;
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(corner, tint(corner));
            for direction in arc {
                let normal = vec2(sx * direction.x, sy * direction.y);
                let outer = center - normal * (radius + half);
                let inner = center - normal * (radius - half);
                let i = mesh.vertices.len() as u32;
                mesh.colored_vertex(outer, tint(outer));
                mesh.colored_vertex(inner, Color::TRANSPARENT);
                if i > base + 1 {
                    mesh.add_triangle(base, i - 2, i);
                    mesh.add_triangle(i - 2, i - 1, i);
                    mesh.add_triangle(i, i - 1, i + 1);
                }
            }
        }
        p.add(mesh);
        p.rect_stroke(page, 12, Stroke::new(1., self.hover), StrokeKind::Outside);
    }
}
