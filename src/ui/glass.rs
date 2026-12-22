use super::icons::{self, Icon};
use egui::{Color32 as Color, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
/// Colors shared by everything Wisp draws itself.
pub(super) struct Palette {
    pub(super) dark: bool,
    /// The window behind the page, and what lies on top of it.
    pub(super) start: Color,
    pub(super) panel: Color,
    pub(super) card: Color,
    pub(super) field: Color,
    pub(super) well: Color,
    pub(super) line: Color,
    pub(super) ink: Color,
    pub(super) muted: Color,
    pub(super) accent: Color,
    pub(super) on_accent: Color,
    pub(super) hover: Color,
}
/// Semibold text for headings.
pub(super) fn strong(px: f32) -> FontId {
    FontId::new(px, egui::FontFamily::Name("Strong".into()))
}
impl Palette {
    pub(super) fn new(dark: bool, black: bool) -> Self {
        let c = |hex: u32| Color::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
        if dark {
            let pick = |graphite, obsidian| c(if black { obsidian } else { graphite });
            Self {
                dark,
                start: pick(0x1b1c1e, 0x0b0b0c),
                panel: pick(0x26272a, 0x161618),
                card: pick(0x303236, 0x26262a),
                field: pick(0x242528, 0x151517),
                well: pick(0x17181a, 0x060607),
                line: pick(0x36383d, 0x2a2a2e),
                ink: c(0xededee),
                muted: c(0xa6a8ad),
                accent: c(0xededee),
                on_accent: c(0x1b1c1e),
                hover: Color::from_white_alpha(15),
            }
        } else {
            Self {
                dark,
                start: c(0xedf1f3),
                panel: c(0xffffff),
                card: c(0xffffff),
                field: c(0xe0e7ea),
                well: c(0xe6ecee),
                line: c(0xd0d9dd),
                ink: c(0x1d2529),
                muted: c(0x56636a),
                accent: c(0x2f6654),
                on_accent: c(0xffffff),
                hover: Color::from_black_alpha(14),
            }
        }
    }
    /// Give egui's own buttons, fields and lists the same look.
    pub(super) fn style(&self, ctx: &egui::Context) {
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.selection.bg_fill = if self.dark {
            Color::from_gray(84)
        } else {
            Color::from_rgb(196, 220, 211)
        };
        visuals.selection.stroke = Stroke::new(1., self.ink);
        visuals.hyperlink_color = self.ink;
        visuals.extreme_bg_color = self.well;
        visuals.text_edit_bg_color = Some(self.well);
        visuals.panel_fill = self.start;
        let w = &mut visuals.widgets;
        for (state, fill, edge) in [
            (&mut w.noninteractive, self.panel, self.line),
            (&mut w.inactive, self.panel, self.line),
            (&mut w.hovered, self.card, self.muted),
            (&mut w.active, self.card, self.ink),
            (&mut w.open, self.card, self.line),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1., edge);
            state.fg_stroke = Stroke::new(1., self.ink);
            state.corner_radius = 8.into();
            state.expansion = 0.;
        }
        w.noninteractive.fg_stroke.color = self.ink;
        // Otherwise egui follows Windows and would pick its other set of colors.
        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, visuals);
        ctx.all_styles_mut(|style| {
            use egui::TextStyle::{Body, Button, Heading, Small};
            style.text_styles.insert(Body, FontId::proportional(14.));
            style.text_styles.insert(Button, FontId::proportional(13.5));
            style.text_styles.insert(Small, FontId::proportional(12.));
            style.text_styles.insert(Heading, strong(18.));
            style.spacing.button_padding = vec2(12., 6.);
            style.spacing.interact_size.y = 30.;
            style.spacing.item_spacing = vec2(8., 6.);
        });
    }
    /// A raised surface: menus, dialogs and the sidebar that slides over a page.
    pub(super) fn pane(&self, p: &egui::Painter, r: Rect, radius: u8, fill: Color) {
        let depth = if self.dark { 2 } else { 1 };
        for (d, a) in [(9., 5), (6., 6), (3., 8), (1., 12)] {
            p.rect_filled(
                r.translate(vec2(0., 3.)).expand(d),
                radius + d as u8,
                Color::from_black_alpha(a * depth),
            );
        }
        self.flat(p, r, radius, fill);
    }
    /// A surface that belongs to what is around it.
    pub(super) fn flat(&self, p: &egui::Painter, r: Rect, radius: u8, fill: Color) {
        p.rect_filled(r, radius, fill);
        p.rect_stroke(r, radius, Stroke::new(1., self.line), StrokeKind::Inside);
    }
    pub(super) fn scrim(&self, ui: &Ui) {
        let alpha = if self.dark { 120 } else { 70 };
        ui.painter()
            .rect_filled(ui.max_rect(), 0, Color::from_black_alpha(alpha));
    }
    /// A dialog with a title. Nothing is returned once the user leaves it.
    pub(super) fn sheet(&self, ui: &mut Ui, size: egui::Vec2, title: &str) -> Option<Ui> {
        let full = ui.max_rect();
        let panel = Rect::from_center_size(full.center(), size.min(full.size() - vec2(16., 16.)));
        self.scrim(ui);
        self.pane(ui.painter(), panel, 16, self.panel);
        if self.button(
            ui,
            panel.right_top() + vec2(-28., 30.),
            Icon::Close,
            &format!("關閉{title}"),
            true,
            false,
        ) || ui.input(|i| {
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panel.contains(p))
        }) {
            return None;
        }
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink2(vec2(24., 20.))));
        body.visuals_mut().override_text_color = Some(self.ink);
        body.heading(title);
        body.add_space(12.);
        Some(body)
    }
    pub(super) fn switch(&self, ui: &Ui, response: &egui::Response, on: bool, enabled: bool) {
        let r = Rect::from_center_size(response.rect.center(), vec2(40., 24.));
        let t = ui
            .ctx()
            .animate_bool_with_time(response.id.with("switch"), on, 0.13);
        let off = self.muted.lerp_to_gamma(self.panel, 0.55);
        let dim = |c: Color| if enabled { c } else { c.gamma_multiply(0.45) };
        let p = ui.painter();
        p.rect_filled(r, 12, dim(off.lerp_to_gamma(self.accent, t)));
        p.circle_filled(
            pos2(r.left() + 12. + 16. * t, r.center().y),
            9.,
            dim(if self.dark && !on {
                self.ink
            } else {
                self.on_accent
            }),
        );
        if response.has_focus() {
            p.rect_stroke(
                r.expand(3.),
                15,
                Stroke::new(1.5, self.ink),
                StrokeKind::Middle,
            );
        }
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
    pub(super) fn paint_button(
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
            self.ink.lerp_to_gamma(self.muted, 0.55 * (1. - t))
        };
        icons::draw_scaled(ui.painter(), c, icon, color, active, 1. - 0.06 * press);
        enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
    }
    pub(super) fn label(&self, ui: &Ui, r: Rect, text: &str, px: f32, color: Color) {
        self.text(ui, r, text, FontId::proportional(px), color);
    }
    /// One line, shortened when it does not fit.
    pub(super) fn text(&self, ui: &Ui, r: Rect, text: &str, font: FontId, color: Color) {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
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
                mesh.colored_vertex(v, self.start);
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
            let center = corner + vec2(sx, sy) * radius;
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(corner, self.start);
            for direction in arc {
                let normal = vec2(sx * direction.x, sy * direction.y);
                let outer = center - normal * (radius + half);
                let inner = center - normal * (radius - half);
                let i = mesh.vertices.len() as u32;
                mesh.colored_vertex(outer, self.start);
                mesh.colored_vertex(inner, Color::TRANSPARENT);
                if i > base + 1 {
                    mesh.add_triangle(base, i - 2, i);
                    mesh.add_triangle(i - 2, i - 1, i);
                    mesh.add_triangle(i, i - 1, i + 1);
                }
            }
        }
        p.add(mesh);
        p.rect_stroke(page, 12, Stroke::new(1., self.line), StrokeKind::Outside);
    }
}
