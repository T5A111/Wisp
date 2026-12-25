use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg,
};
use std::{env, fs, path::PathBuf};

include!("resource.rs");

fn main() {
    #[cfg(feature = "video-interop-test")]
    if env::var("TARGET").unwrap().ends_with("-windows-msvc") {
        let root = "GSTREAMER_1_0_ROOT_MSVC_X86_64";
        println!("cargo:rerun-if-env-changed={root}");
        println!("cargo:rerun-if-changed=tests/video_interop.c");
        let sdk = PathBuf::from(env::var_os(root).expect("Run scripts/dev-env.ps1 first"));
        cc::Build::new()
            .compiler("clang-cl.exe")
            .include(sdk.join("lib/gstreamer-1.0/include"))
            .include(sdk.join("include/orc-0.4"))
            .include(sdk.join("include/gstreamer-1.0"))
            .include(sdk.join("include/glib-2.0"))
            .include(sdk.join("lib/glib-2.0/include"))
            .file("tests/video_interop.c")
            .compile("wisp_video_probe");
        println!(
            "cargo:rustc-link-search=native={}",
            sdk.join("lib").display()
        );
        for lib in [
            "gstapp-1.0",
            "gstvideo-1.0",
            "gstd3d11-1.0",
            "gstreamer-1.0",
            "glib-2.0",
            "opengl32",
        ] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    println!("cargo:rerun-if-changed=assets");
    // GStreamer's Windows scanner command includes the ANSI executable
    // path and expects UTF-8, including when Wisp lives under a CJK path.
    if env::var("TARGET").unwrap().ends_with("-windows-msvc") {
        let manifest =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets/wisp.manifest");
        println!("cargo:rerun-if-changed=resource.rs");
        resources(&manifest.with_file_name("app.svg"), "Wisp");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        // Loaded with the first video or sound. GIO reads the registry entries of all
        // installed programs as soon as it is loaded, two seconds of CPU in every process.
        println!("cargo:rustc-link-lib=delayimp");
        for lib in [
            "gstplay-1.0-0",
            "gstapp-1.0-0",
            "gstaudio-1.0-0",
            "gstvideo-1.0-0",
            "gstbase-1.0-0",
            "gstreamer-1.0-0",
            "gio-2.0-0",
            "gobject-2.0-0",
            "glib-2.0-0",
        ] {
            println!("cargo:rustc-link-arg=/DELAYLOAD:{lib}.dll");
        }
    }
    let sources = [
        ("Layout", "assets/line/layout.svg"),
        ("Back", "assets/line/back.svg"),
        ("Forward", "assets/line/forward.svg"),
        ("Reload", "assets/line/reload.svg"),
        ("Star", "assets/line/star.svg"),
        ("Saved", "assets/line/saved.svg"),
        ("Books", "assets/line/books.svg"),
        ("Download", "assets/line/download.svg"),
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
        ("Private", "assets/line/private.svg"),
        ("Print", "assets/line/print.svg"),
        ("Shield", "assets/line/shield.svg"),
        ("Key", "assets/line/key.svg"),
        ("Keyboard", "assets/line/keyboard.svg"),
        ("Info", "assets/line/info.svg"),
        ("Palette", "assets/line/palette.svg"),
        ("Translate", "assets/line/translate.svg"),
        ("Play", "assets/line/play.svg"),
        ("Down", "assets/line/down.svg"),
        ("Sound", "assets/line/sound.svg"),
        ("Mute", "assets/line/mute.svg"),
        ("Trash", "assets/line/trash.svg"),
        ("Edit", "assets/line/edit.svg"),
        ("Folder", "assets/line/folder.svg"),
        ("Report", "assets/line/report.svg"),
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
        let logical = if name == "Logo" { 19. } else { width };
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
