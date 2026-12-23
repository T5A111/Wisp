include!("../resource.rs");

fn main() {
    let here = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    for file in ["../resource.rs", "../assets/app.svg", "setup.manifest"] {
        println!("cargo:rerun-if-changed={file}");
    }
    resources(&here.join("../assets/app.svg"), "Wisp");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        here.join("setup.manifest").display()
    );
}
