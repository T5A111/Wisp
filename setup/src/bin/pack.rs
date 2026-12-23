//! Builds the installer and signs what the browser checks before an update.
//!
//!     pack keygen <private key> <public key>
//!     pack build <version> <wisp.exe> <runtime> <licenses> <starter> <key> <public key> <out>
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use windows::Win32::System::LibraryLoader::*;
use windows::core::HSTRING;
use wisp_setup::RT_RCDATA;
use wisp_setup::{PROGRAM, STARTER_IN, number, pack};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn bytes(text: &str) -> Result<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return Err("a key has 64 hexadecimal digits".into());
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)?;
    }
    Ok(out)
}

fn random() -> [u8; 32] {
    #[link(name = "bcryptprimitives", kind = "raw-dylib")]
    unsafe extern "system" {
        fn ProcessPrng(data: *mut u8, size: usize) -> i32;
    }
    let mut out = [0; 32];
    // SAFETY: Windows fills exactly these bytes.
    assert!(unsafe { ProcessPrng(out.as_mut_ptr(), out.len()) } != 0);
    out
}

/// The libraries that a program or library asks for when it is loaded or later.
fn imports(path: &Path) -> Result<Vec<String>> {
    let data = fs::read(path)?;
    let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let read = || {
        let pe = u32_at(0x3c)? as usize;
        let sections = u16_at(pe + 6)? as usize;
        let optional = pe + 24;
        let table = optional + u16_at(pe + 20)? as usize;
        // Only 64 bit programs.
        (u16_at(optional)? == 0x20b).then_some(())?;
        let place = |address: u32| {
            (0..sections).find_map(|i| {
                let at = table + i * 40;
                let (start, size) = (u32_at(at + 12)?, u32_at(at + 16)?);
                let inside = (start..start + size).contains(&address);
                inside.then(|| Some((address - start + u32_at(at + 20)?) as usize))?
            })
        };
        let mut names = vec![];
        // Directory 1 is the import table and 13 the delayed one.
        for (directory, size, name) in [(1, 20, 12), (13, 32, 4)] {
            let address = u32_at(optional + 112 + directory * 8)?;
            let Some(mut at) = place(address).filter(|_| address != 0) else {
                continue;
            };
            while let Some(name) = u32_at(at + name).filter(|name| *name != 0) {
                let text = &data[place(name)?..];
                let end = text.iter().position(|b| *b == 0)?;
                names.push(std::str::from_utf8(&text[..end]).ok()?.to_lowercase());
                at += size;
            }
        }
        Some(names)
    };
    read().ok_or_else(|| format!("{} is no 64 bit program", path.display()).into())
}

/// Every library that belongs to Windows itself.
fn system(name: &str) -> bool {
    const SYSTEM: &[&str] = &[
        "advapi32",
        "avrt",
        "bcrypt",
        "bcryptprimitives",
        "combase",
        "comctl32",
        "comdlg32",
        "crypt32",
        "d2d1",
        "d3d11",
        "d3d12",
        "dbghelp",
        "dnsapi",
        "dsound",
        "dwmapi",
        "dwrite",
        "dxgi",
        "gdi32",
        "imm32",
        "iphlpapi",
        "kernel32",
        "mf",
        "mfplat",
        "mfreadwrite",
        "mmdevapi",
        "msimg32",
        "ntdll",
        "ole32",
        "oleaut32",
        "opengl32",
        "shell32",
        "shlwapi",
        "user32",
        "uxtheme",
        "winmm",
        "wldap32",
        "ws2_32",
        "d3dcompiler_47",
        "d3d9",
        "propsys",
        "setupapi",
        "version",
        "userenv",
        "secur32",
        "ncrypt",
        "winspool.drv",
        "rpcrt4",
    ];
    name.starts_with("api-ms-win-") || SYSTEM.contains(&name.trim_end_matches(".dll"))
}

/// What the browser needs from the folder where it was built, and nothing else. The
/// media package has more libraries, some of them with terms that do not fit.
fn collect(exe: &Path, runtime: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut there = HashMap::new();
    for entry in fs::read_dir(runtime)? {
        let path = entry?.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        there.insert(name.to_lowercase(), (name, path));
    }
    let mut out = BTreeMap::from([(PROGRAM.to_owned(), exe.to_owned())]);
    let scanner = "gst-plugin-scanner.exe";
    out.insert(scanner.into(), runtime.join(scanner));
    for entry in fs::read_dir(runtime.join("gst-plugins"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|kind| kind == "dll") {
            let name = path.file_name().unwrap().to_string_lossy();
            out.insert(format!("gst-plugins/{name}"), path);
        }
    }
    let mut open: Vec<PathBuf> = out.values().cloned().collect();
    while let Some(path) = open.pop() {
        for name in imports(&path)? {
            if system(&name) {
                continue;
            }
            let (shown, path) = there
                .get(&name)
                .ok_or_else(|| format!("{name} is missing, {} needs it", path.display()))?;
            if out.insert(shown.clone(), path.clone()).is_none() {
                open.push(path.clone());
            }
        }
    }
    for name in out.keys() {
        if ["x264", "x265"].iter().any(|bad| name.contains(bad)) {
            return Err(format!("{name} must not be distributed").into());
        }
    }
    Ok(out)
}

fn folder(from: &Path, to: &str, out: &mut BTreeMap<String, PathBuf>) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let name = format!("{to}/{}", path.file_name().unwrap().to_string_lossy());
        if path.is_dir() {
            folder(&path, &name, out)?;
        } else {
            out.insert(name, path);
        }
    }
    Ok(())
}

/// Add the files to a copy of the starter, which makes it the installer.
fn embed(program: &Path, parts: &[(&str, &[u8])]) -> Result<()> {
    // SAFETY: The data lives until the update has ended.
    unsafe {
        let update = BeginUpdateResourceW(&HSTRING::from(program), false)?;
        for (name, data) in parts {
            UpdateResourceW(
                update,
                RT_RCDATA,
                &HSTRING::from(*name),
                0,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            )?;
        }
        EndUpdateResourceW(update, false)?;
    }
    Ok(())
}

fn build(args: &[String]) -> Result<()> {
    let [version, exe, runtime, licenses, starter, key, public, out] = args else {
        return Err("see the first lines of pack.rs".into());
    };
    number(version).ok_or("the version needs three numbers")?;
    let key = SigningKey::from_bytes(&bytes(&fs::read_to_string(key)?)?);
    let known = VerifyingKey::from_bytes(&bytes(&fs::read_to_string(public)?)?)?;
    if key.verifying_key() != known {
        return Err("the key does not belong to the one in the browser".into());
    }
    let mut files = collect(Path::new(exe), Path::new(runtime))?;
    files.insert(STARTER_IN.into(), starter.into());
    folder(Path::new(licenses), "licenses", &mut files)?;
    let files: Vec<_> = files.into_iter().collect();
    let mut total = 0;
    for (_, path) in &files {
        total += fs::metadata(path)?.len();
    }
    let mut data = vec![];
    // Tests need many installers, and not the smallest ones.
    let level = std::env::var("WISP_PACK_LEVEL").ok();
    let level = level.and_then(|level| level.parse().ok()).unwrap_or(19);
    pack(&files, &mut data, level)?;
    let out = Path::new(out);
    fs::create_dir_all(out)?;
    let name = format!("WispSetup-{version}.exe");
    let setup = out.join(&name);
    fs::copy(starter, &setup)?;
    let about = format!("{version} {total}");
    embed(&setup, &[("ABOUT", about.as_bytes()), ("FILES", &data)])?;

    let content = fs::read(&setup)?;
    let manifest = format!(
        "{{\"version\":\"{version}\",\"size\":{},\"sha256\":\"{}\"}}\n",
        content.len(),
        hex(&Sha256::digest(&content))
    );
    fs::write(out.join("update.json"), &manifest)?;
    let signature = key.sign(manifest.as_bytes());
    fs::write(out.join("update.sig"), hex(&signature.to_bytes()))?;
    println!(
        "{name}: {} files, {} MB, {} MB installed",
        files.len(),
        content.len() / 1_000_000,
        total / 1_000_000
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("keygen") if args.len() == 3 => {
            use std::io::Write;
            let key = SigningKey::from_bytes(&random());
            // An existing key is never replaced.
            let mut file = fs::File::create_new(&args[1])?;
            file.write_all(hex(&key.to_bytes()).as_bytes())?;
            fs::write(&args[2], hex(key.verifying_key().as_bytes()))?;
            Ok(())
        }
        Some("build") => build(&args[1..]),
        _ => Err("see the first lines of pack.rs".into()),
    }
}
