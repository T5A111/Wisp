use egui::{ColorImage, Context, TextureHandle};
use libservo::{PixelFormat, WebView};
use std::rc::Rc;
use url::{Origin, Url};

pub struct IconCache(quick_cache::unsync::Cache<Origin, Favicon>);

impl Default for IconCache {
    fn default() -> Self {
        Self(quick_cache::unsync::Cache::new(128))
    }
}

impl IconCache {
    pub fn get(&self, url: &Url) -> Option<&Favicon> {
        self.0.get(&url.origin())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn upload(&mut self, ctx: &Context, url: &Url, bytes: Rc<[u8]>, color: bool) -> Favicon {
        if !matches!(url.scheme(), "http" | "https") {
            return Favicon::new(ctx, bytes, color);
        }
        let origin = url.origin();
        // A page can change its favicon (e.g. unread count) without navigating.
        if let Some(icon) = self.0.get(&origin)
            && icon.rgba == bytes
        {
            return icon.clone();
        }
        let icon = Favicon::new(ctx, bytes, color);
        self.0.insert(origin, icon.clone());
        icon
    }
}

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
    if matches!(icon.format, PixelFormat::RGBA8) {
        let bitmap =
            image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(icon.width, icon.height, data)?;
        return from_servo(&bitmap);
    }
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
    from_servo(&bitmap)
}

fn from_servo(img: &impl image::GenericImageView<Pixel = image::Rgba<u8>>) -> Option<Vec<u8>> {
    // Servo delivers premultiplied pixels. Filter in that space, then convert
    // only the 32x32 result to straight alpha for SQLite and egui.
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let longest = u64::from(w.max(h));
    let fit = |v: u32| ((u64::from(v) * 32 + longest / 2) / longest).max(1) as u32;
    let (x, y) = (fit(w), fit(h));
    let scaled = image::imageops::resize(img, x, y, image::imageops::FilterType::Triangle);
    let mut rgba = if x == y {
        scaled.into_raw()
    } else {
        let mut canvas = image::RgbaImage::new(32, 32);
        image::imageops::replace(
            &mut canvas,
            &scaled,
            i64::from((32 - x) / 2),
            i64::from((32 - y) / 2),
        );
        canvas.into_raw()
    };
    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(*a);
        if alpha != 0 && alpha != 255 {
            for c in [r, g, b] {
                *c = ((u16::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    usable(&rgba).then_some(rgba)
}

#[test]
fn rectangular_icons_preserve_shape_and_alpha() {
    for (w, h, x, y) in [(64, 32, 0, 8), (16, 32, 8, 0)] {
        let pixels = thumbnail(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([255, 0, 0, 128]),
        ))
        .unwrap();
        for (i, pixel) in pixels.chunks_exact(4).enumerate() {
            let inside = (x..32 - x).contains(&(i % 32)) && (y..32 - y).contains(&(i / 32));
            assert_eq!(pixel, if inside { &[255, 0, 0, 128] } else { &[0; 4] });
        }
    }
}

pub fn usable(rgba: &[u8]) -> bool {
    rgba.len() == 32 * 32 * 4 && rgba.as_chunks::<4>().0.iter().any(|p| p[3] >= 16)
}

pub fn thumbnail(mut bitmap: image::RgbaImage) -> Option<Vec<u8>> {
    for pixel in bitmap.pixels_mut() {
        let a = u16::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    from_servo(&bitmap)
}

#[derive(Clone)]
pub struct Favicon {
    pub rgba: Rc<[u8]>,
    pub texture: TextureHandle,
    backing: Option<egui::Color32>,
}
impl Favicon {
    pub fn backing(&self, ink: egui::Color32) -> Option<egui::Color32> {
        self.backing
            .filter(|color| (color.r() > 128) == (ink.r() > 128))
    }

    fn new(ctx: &Context, rgba: Rc<[u8]>, color: bool) -> Self {
        let mut display = std::borrow::Cow::Borrowed(rgba.as_ref());
        if !color {
            for p in display.to_mut().as_chunks_mut::<4>().0 {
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
