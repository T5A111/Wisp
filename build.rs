use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg,
};
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let sources = [
        ("Layout", "assets/line/layout.svg"),
        ("Back", "assets/line/back.svg"),
        ("Forward", "assets/line/forward.svg"),
        ("Reload", "assets/line/reload.svg"),
        ("Star", "assets/line/star.svg"),
        ("Saved", "assets/line/saved.svg"),
        ("Books", "assets/line/books.svg"),
        ("Fold", "assets/line/fold.svg"),
        ("Unfold", "assets/line/unfold.svg"),
        ("Close", "assets/line/close.svg"),
        ("Max", "assets/line/max.svg"),
        ("Restore", "assets/line/restore.svg"),
        ("Min", "assets/line/min.svg"),
        ("Globe", "assets/line/globe.svg"),
        ("Pin", "assets/line/pin.svg"),
        ("Search", "assets/line/search.svg"),
        ("Settings", "assets/line/settings.svg"),
        ("Expand", "assets/line/expand.svg"),
        ("Sliders", "assets/line/sliders.svg"),
        ("Check", "assets/line/check.svg"),
        ("Plus", "assets/line/plus.svg"),
        ("Sleep", "assets/line/sleep.svg"),
        ("History", "assets/line/history.svg"),
        ("Profile", "assets/line/profile.svg"),
        ("Logo", "assets/wisp.svg"),
    ];
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Each cell covers 24 logical pixels. At 1x and 2x the mip levels align
    // with the pixel grid and leave transparent padding around the glyph.
    const CELL: u32 = 24;
    const SIZE: u32 = CELL * 4;
    const COLS: usize = 5;
    let rows = sources.len().div_ceil(COLS);
    let side = SIZE as usize;
    let mut alpha = vec![0u8; rows * COLS * side * side];
    let mut variants = String::new();
    for (i, (name, path)) in sources.into_iter().enumerate() {
        let data = fs::read(path).unwrap();
        let svg = usvg::Tree::from_data(&data, &usvg::Options::default()).unwrap();
        let mut image = Pixmap::new(SIZE, SIZE).unwrap();
        let width = svg.size().width();
        let logical = if name == "Logo" { 23. } else { width };
        assert!(
            logical < CELL as f32 && width == svg.size().height(),
            "{path}"
        );
        let scale = logical * 4. / width;
        let offset = (SIZE as f32 - logical * 4.) / 2.;
        resvg::render(
            &svg,
            Transform::from_row(scale, 0., 0., scale, offset, offset),
            &mut image.as_mut(),
        );
        for (y, row) in image.pixels().chunks_exact(side).enumerate() {
            let start = ((i / COLS * side + y) * COLS + i % COLS) * side;
            for (dst, px) in alpha[start..start + side].iter_mut().zip(row) {
                *dst = px.alpha();
            }
        }
        variants.push_str(name);
        variants.push(',');
    }
    fs::write(out.join("icons.alpha"), alpha).unwrap();
    fs::write(out.join("icons.rs"),format!(
        "#[derive(Clone,Copy,PartialEq)] pub enum Icon {{ {variants} }} const CELL:f32={CELL}.0; const SIZE:usize={SIZE}; const ROWS:usize={rows}; const COLS:usize={COLS};"
    )).unwrap();
}
