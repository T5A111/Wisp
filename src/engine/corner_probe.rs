use super::*;
use egui_glow::glow::{self, HasContext};

// Isolate cached-page composition. Synchronous query collection and presentation
// are outside the measured interval. Do not interpret these timings as FPS.
pub(super) fn benchmark(h: &mut ServoHost) {
    let gl = h.context.glow_gl_api();
    if !gl.supported_extensions().contains("GL_ARB_timer_query") {
        println!("GPU timer unavailable");
        return;
    }
    let mut samples = Vec::with_capacity(40);
    // SAFETY: Same current surfman context and window thread as corner_probe.
    // No concurrent timer on the cached-page path. End before reading the
    // result and delete the query on this context before testing the next DPI.
    unsafe {
        let query = gl.create_query().unwrap();
        for i in 0..45 {
            gl.begin_query(glow::TIME_ELAPSED, query);
            let close = h.compose();
            gl.end_query(glow::TIME_ELAPSED);
            let ns = gl.get_query_parameter_u64(query, glow::QUERY_RESULT);
            h.context.present();
            if close {
                break;
            }
            if i >= 5 {
                samples.push(ns);
            }
        }
        gl.delete_query(query);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    assert_eq!(samples.len(), 40);
    samples.sort_unstable();
    println!(
        "GPU composite_us median={} p95={}",
        samples[19] / 1000,
        samples[37] / 1000
    );
}

pub(super) fn corner_probe(h: &mut ServoHost, scale: f32) {
    assert!(!h.compose());
    let p = h.viewport;
    assert_eq!(h.content.size(), p.size);
    let gl = h.context.glow_gl_api();
    // SAFETY: compose made the shared surfman context current on the window
    // thread. Both framebuffer owners live until all synchronous queries finish.
    let samples = || unsafe {
        (
            gl.get_parameter_i32(glow::SAMPLE_BUFFERS),
            gl.get_parameter_i32(glow::SAMPLES),
        )
    };
    let read = |ctx: &dyn RenderingContext| {
        let size = ctx.size();
        ctx.read_to_image(DeviceIntRect::from_origin_and_size(
            DeviceIntPoint::zero(),
            DeviceIntSize::new(size.width as i32, size.height as i32),
        ))
        .unwrap()
    };
    h.content.prepare_for_rendering();
    let page_samples = samples();
    let page = read(h.content.as_ref());
    h.context.prepare_for_rendering();
    let window_samples = samples();
    let frame = read(h.context.as_ref());
    h.context.present();
    let dpi = h.chrome.test_dpi.unwrap_or(h.window.scale_factor() as f32);
    println!(
        "AA page={scale} window={dpi} origin={},{} samples={page_samples:?}/{window_samples:?}",
        p.x, p.y
    );
    let px = |v: u32| (v as f32 * scale).round() as u32;
    assert!(p.size.width > px(360) && p.size.height > px(192));
    image::imageops::crop_imm(&frame, p.x, p.y, px(360), px(192))
        .to_image()
        .save(format!("target/corners-{scale}-ui-{dpi}.png"))
        .unwrap();
    // Compare the same frame before and after blitting, in physical pixels.
    for (i, label) in ["fill", "overflow", "image", "avatar"].iter().enumerate() {
        let x = px(32 + i as u32 * 88);
        let y = px(32);
        let size = px(64);
        let red = |u, v| page.get_pixel(x + u, y + v)[0];
        assert!(
            red(0, 0) > 245 && red(size / 2, size / 2) < 10,
            "{label} missing"
        );
        // Distinguish the circular avatar from a 12px rounded rectangle.
        assert_eq!(red(px(6), px(6)) > 128, i == 3, "{label} radius");
        let mut changed = 0;
        for u in 0..size {
            for v in 0..size {
                if page.get_pixel(x + u, y + v) != frame.get_pixel(p.x + x + u, p.y + y + v) {
                    changed += 1;
                }
            }
        }
        measure(label, px(if i == 3 { 32 } else { 12 }), |u, v| {
            255 - red(u, v)
        });
        println!("AA {label} changed={changed}");
        assert_eq!(changed, 0, "unexpected change in page pixels for {label}");
    }
    // Scroll containers clip children at the padding edge. Only compare
    // integral device borders against the continuous reference circle.
    for (i, (label, radius, border)) in [
        ("thin", 8, 1),
        ("hidden", 16, 4),
        ("auto", 16, 4),
        ("round", 32, 0),
    ]
    .into_iter()
    .enumerate()
    {
        if (border as f32 * scale).fract() != 0. {
            continue;
        }
        let x = px(32 + i as u32 * 88 + border);
        let y = px(120 + border);
        let r = px(radius - border);
        let coverage = |u, v| 255 - page.get_pixel(x + u, y + v)[0];
        assert!(
            coverage(0, 0) < 10 && coverage(r, r) > 245,
            "{label} missing"
        );
        let error = measure(label, r, coverage);
        assert!(error < 0.08, "{label} padding edge error {error}");
    }
    // The window frame uses its own DPI. Its outside stroke can also affect
    // coverage, so these are composite values, not raw mask alpha.
    let r = (12. * dpi).round() as u32;
    for (label, right, bottom) in [
        ("frame-tl", false, false),
        ("frame-tr", true, false),
        ("frame-bl", false, true),
        ("frame-br", true, true),
    ] {
        let red = |u, v| {
            let x = if right { p.size.width - 1 - u } else { u };
            let y = if bottom { p.size.height - 1 - v } else { v };
            frame.get_pixel(p.x + x, p.y + y)[0]
        };
        let base = red(0, 0) as f32;
        assert!(base < 220. && red(r, r) > 245);
        let error = measure(label, r, |u, v| {
            ((red(u, v) as f32 - base) * 255. / (255. - base)).round() as u8
        });
        assert!(error < 0.08, "{label} coverage error {error}");
    }
}

fn measure(label: &str, r: u32, coverage: impl Fn(u32, u32) -> u8) -> f32 {
    let (mut partial, mut edge, mut error) = (0, 0, 0.);
    for x in 0..r {
        for y in 0..r {
            let mut inside = 0;
            for i in 0..16 {
                for j in 0..16 {
                    let d = |v, k| (r - v) as f32 - (k as f32 + 0.5) / 16.;
                    if d(x, i).powi(2) + d(y, j).powi(2) <= (r * r) as f32 {
                        inside += 1;
                    }
                }
            }
            if inside == 0 || inside == 256 {
                continue;
            }
            let actual = coverage(x, y);
            edge += 1;
            partial += usize::from((1..255).contains(&actual));
            error += (actual as f32 / 255. - inside as f32 / 256.).abs();
        }
    }
    println!(
        "AA {label} r={r} partial={partial}/{edge} mean_error={:.3}",
        error / edge as f32
    );
    error / edge as f32
}
