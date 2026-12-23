// Included by both build scripts: the icon and version that Windows shows for a program.

/// PNG images in one icon file.
fn icon(svg: &std::path::Path) -> Vec<u8> {
    let data = std::fs::read(svg).unwrap();
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).unwrap();
    let images: Vec<(u32, Vec<u8>)> = [16u32, 20, 24, 32, 40, 48, 64, 256]
        .into_iter()
        .map(|side| {
            let mut image = resvg::tiny_skia::Pixmap::new(side, side).unwrap();
            let scale = side as f32 / tree.size().width();
            let transform = resvg::tiny_skia::Transform::from_scale(scale, scale);
            resvg::render(&tree, transform, &mut image.as_mut());
            (side, image.encode_png().unwrap())
        })
        .collect();
    let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut offset = 6 + 16 * images.len() as u32;
    for (side, png) in &images {
        // 256 is written as 0.
        out.extend([*side as u8, *side as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((png.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend(png);
    }
    out
}

/// Compile the resources with the tool of the Windows SDK and link them.
fn resources(svg: &std::path::Path, description: &str) {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("app.ico"), icon(svg)).unwrap();
    let numbers = format!("{},0", version.replace('.', ","));
    let text = format!(
        r#"#pragma code_page(65001)
1 ICON "app.ico"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040404B0"
  BEGIN
   VALUE "FileDescription", "{description}"
   VALUE "FileVersion", "{version}"
   VALUE "ProductName", "Wisp"
   VALUE "ProductVersion", "{version}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0404, 1200
 END
END
"#
    );
    std::fs::write(out.join("app.rc"), text).unwrap();
    let kits = std::path::Path::new(&std::env::var_os("ProgramFiles(x86)").unwrap())
        .join(r"Windows Kits\10\bin");
    let mut tools: Vec<_> = std::fs::read_dir(&kits)
        .expect("Windows SDK")
        .flatten()
        .map(|entry| entry.path().join(r"x64\rc.exe"))
        .filter(|path| path.is_file())
        .collect();
    tools.sort();
    let status = std::process::Command::new(tools.last().expect("rc.exe of the Windows SDK"))
        .args(["/nologo", "app.rc"])
        .current_dir(&out)
        .status()
        .unwrap();
    assert!(status.success(), "rc.exe");
    println!(
        "cargo:rustc-link-arg-bins={}",
        out.join("app.res").display()
    );
}
