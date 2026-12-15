use egui::{ColorImage, Context, TextureHandle};
use libservo::{PixelFormat, WebView};

pub fn pixels(view: &WebView) -> Option<Vec<u8>> {
    let icon = view.favicon()?;
    if !(2..=1024).contains(&icon.width) || !(2..=1024).contains(&icon.height) {
        return None;
    }
    let size = [icon.width as usize, icon.height as usize];
    let channels = match icon.format {
        PixelFormat::K8 => 1,
        PixelFormat::KA8 => 2,
        PixelFormat::RGB8 => 3,
        PixelFormat::RGBA8 | PixelFormat::BGRA8 => 4,
    };
    let data = icon.data().get(..size[0] * size[1] * channels)?;
    let mut pixels = Vec::with_capacity(size[0] * size[1] * 4);
    for bytes in data.chunks_exact(channels) {
        let [r, g, b, a] = match bytes {
            [k] => [*k, *k, *k, 255],
            [k, a] => [*k, *k, *k, *a],
            [r, g, b] => [*r, *g, *b, 255],
            [b, g, r, a] if matches!(icon.format, PixelFormat::BGRA8) => [*r, *g, *b, *a],
            [r, g, b, a] => [*r, *g, *b, *a],
            _ => return None,
        };
        pixels.extend([r, g, b, a]);
    }
    let bitmap = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, pixels)?;
    let rgba = thumbnail(&bitmap);
    usable(&rgba).then_some(rgba)
}

pub fn usable(rgba: &[u8]) -> bool {
    rgba.len() == 32 * 32 * 4 && rgba.as_chunks::<4>().0.iter().any(|p| p[3] >= 16)
}

pub fn thumbnail(img: &image::RgbaImage) -> Vec<u8> {
    image::imageops::resize(img, 32, 32, image::imageops::FilterType::Triangle).into_raw()
}

#[derive(Clone)]
pub struct Favicon {
    pub rgba: Vec<u8>,
    pub texture: TextureHandle,
    backing: Option<egui::Color32>,
}
impl Favicon {
    pub fn backing(&self, ink: egui::Color32) -> Option<egui::Color32> {
        self.backing
            .filter(|color| (color.r() > 128) == (ink.r() > 128))
    }

    pub fn new(ctx: &Context, rgba: Vec<u8>, color: bool) -> Self {
        let mut display = rgba.clone();
        if !color {
            for p in display.as_chunks_mut::<4>().0 {
                let gray = ((54 * p[0] as u32 + 183 * p[1] as u32 + 19 * p[2] as u32) >> 8) as u8;
                p[..3].fill(gray);
            }
        }
        // Compute once at texture upload. Avoid losing dark silhouettes on
        // charcoal tabs or white glyphs on light tabs, without recoloring logos.
        let mut total = 0u32;
        let mut dark = 0;
        let mut light = 0;
        for &[r, g, b, a] in display.as_chunks::<4>().0 {
            let y = (54 * r as u32 + 183 * g as u32 + 19 * b as u32) >> 8;
            total += a as u32;
            if y < 96 {
                dark += a as u32;
            }
            if y > 180 {
                light += a as u32;
            }
        }
        let backing = if dark * 4 > total * 3 {
            Some(egui::Color32::from_gray(235))
        } else if light * 4 > total * 3 {
            Some(egui::Color32::from_gray(45))
        } else {
            None
        };
        Self {
            backing,
            texture: ctx.load_texture(
                "favicon",
                ColorImage::from_rgba_unmultiplied([32, 32], &display),
                egui::TextureOptions::LINEAR,
            ),
            rgba,
        }
    }
}
