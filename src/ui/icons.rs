use egui::{Color32, Painter, Pos2, Rect, TextureHandle, pos2, vec2};

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub fn install(ctx: &egui::Context) {
    let image = egui::ColorImage::new(
        [SIZE * COLS, SIZE * ROWS],
        include_bytes!(concat!(env!("OUT_DIR"), "/icons.alpha"))
            .iter()
            .copied()
            .map(Color32::from_white_alpha)
            .collect(),
    );
    let atlas = ctx.load_texture(
        "Wisp icons",
        image,
        egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        },
    );
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("atlas"), atlas));
}

pub fn draw(p: &Painter, c: Pos2, icon: Icon, color: Color32, active: bool) {
    draw_scaled(p, c, icon, color, active, 1.);
}

pub fn draw_scaled(p: &Painter, c: Pos2, icon: Icon, color: Color32, active: bool, scale: f32) {
    let atlas = p
        .ctx()
        .data(|d| d.get_temp::<TextureHandle>(egui::Id::unique("atlas")))
        .unwrap();
    let icon = if active && icon == Icon::Star {
        Icon::Saved
    } else {
        icon
    };
    let size = CELL * scale;
    let i = icon as usize;
    let uv = Rect::from_min_size(
        pos2(
            (i % COLS) as f32 / COLS as f32,
            (i / COLS) as f32 / ROWS as f32,
        ),
        vec2(1. / COLS as f32, 1. / ROWS as f32),
    );
    p.image(
        atlas.id(),
        Rect::from_center_size(c, vec2(size, size)),
        uv,
        color,
    );
}
