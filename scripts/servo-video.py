"""Build a separate Windows HTML video test binary from the pinned Servo sources.

Run from the Wisp root after dev-env.ps1. Only generated files under target
are written. Never patch the Cargo cache, Wisp's lockfile or release binary.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tomllib

root = Path.cwd()
out = root / "target/video49"
rev = tomllib.loads(Path("Cargo.toml").read_text())["dependencies"]["libservo"]["rev"]
cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "git/checkouts"
source = next((path for path in cache.glob(f"servo-*/{rev[:7]}")
               if subprocess.check_output(["git", "-C", path, "rev-parse", "HEAD"],
                                          text=True).strip() == rev), None)
if source is None:
    raise SystemExit(f"Missing pinned Servo {rev} in {cache}. Run cargo fetch --locked first.")
overlay = root / "vendor/video49"


def write(path, data):
    if isinstance(data, str):
        data = data.encode()
    if not path.exists() or path.read_bytes() != data:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def prepare():
    crates = {"servo-paint-api": "shared/paint", "servo-script": "script",
              "servo-media-gstreamer": "media/backends/gstreamer", "servo-media-player": "media/player"}
    manifest = Path("Cargo.toml").read_text()
    manifest = manifest.replace('path = "vendor/', 'path = "../../vendor/')
    anchor = 'servo-media-player = { path = "../../vendor/servo-media-player" }'
    if manifest.count(anchor) != 1:
        raise ValueError("Review Servo patches in Cargo.toml before building the overlay")
    manifest = manifest.replace(anchor, "\n".join(
        f'{name} = {{ path = "servo/{name}" }}' for name in crates))
    manifest += '\n[[bin]]\nname = "wisp-video"\npath = "../../src/main.rs"\n'
    manifest += '\n[workspace]\nresolver = "2"\nexclude = ["servo"]\n'
    write(out / "Cargo.toml", manifest)
    manifest = '[workspace]\nresolver = "2"\nmembers = ' + json.dumps(list(crates)) + '\n'
    upstream = (source / "Cargo.toml").read_text(encoding="utf8")
    workspace = upstream[upstream.index("[workspace.package]"):upstream.index("[profile.")]
    manifest += re.sub(r'path = "components/[^"]+"',
                       f'git = "https://github.com/servo/servo.git", rev = "{rev}"', workspace)
    write(out / "servo/Cargo.toml", manifest)
    write(out / "build.rs", Path("build.rs").read_bytes())
    for asset in Path("assets").rglob("*"):
        if asset.is_file():
            write(out / asset, asset.read_bytes())
    write(out / "tests/video_interop.c", Path("tests/video_interop.c").read_bytes())
    unused = set(overlay.glob("*/*.diff"))
    for name, rel in crates.items():
        folder = root / "vendor/servo-media-player" if name == "servo-media-player" else source / "components" / rel
        for f in folder.rglob("*"):
            if not f.is_file():
                continue
            relative = f.relative_to(folder)
            if name == "servo-media-gstreamer" and len(relative.parts) > 1:
                continue
            target = out / "servo" / name / relative
            patch = overlay / name / (f.name + ".diff")
            if patch.exists():
                unused.remove(patch)
                data = apply_diff(f.read_text(encoding="utf8"), patch)
            else:
                data = f.read_bytes()
            write(target, data)
    if unused:
        raise ValueError(f"Unapplied Servo patches: {unused}")
    write(out / "servo/servo-paint-api/wisp_video.rs", (overlay / "wisp_video.rs").read_bytes())
    if not (out / "Cargo.lock").exists():
        shutil.copyfile("Cargo.lock", out / "Cargo.lock")


def apply_diff(original, patch):
    lines = original.splitlines(keepends=True)
    result = []
    cursor = 0
    for line in patch.read_text(encoding="utf8").splitlines(keepends=True)[2:]:
        if line.startswith("@@"):
            start = int(line.split()[1].split(",")[0][1:]) - 1
            result.extend(lines[cursor:start])
            cursor = start
        elif line.startswith("+"):
            result.append(line[1:])
        else:
            if line[0] not in " -" or lines[cursor] != line[1:]:
                raise ValueError(f"Source mismatch in {patch} at line {cursor+1}")
            if line.startswith(" "):
                result.append(lines[cursor])
            cursor += 1
    return "".join(result + lines[cursor:])


if __name__ == "__main__":
    prepare()
    cargo = ["cargo", "test", "--manifest-path", str(out / "Cargo.toml"), "--offline",
             "--release", "--features", "video-interop-test", "--no-run", "--bin", "wisp-video",
             "--target-dir", str(root / "target"), "--message-format=json-render-diagnostics"]
    result = subprocess.run(cargo, stdout=subprocess.PIPE, encoding="utf8", check=True)
    exe = next(a["executable"] for a in map(json.loads, result.stdout.splitlines())
               if a.get("executable") and a["target"]["name"] == "wisp-video")
    runtime = root / "target/video49-runtime"
    runtime.mkdir(exist_ok=True)
    shutil.copy2(exe, runtime / "wisp-video.exe")
