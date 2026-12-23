"""Collect the terms of everything that the installer distributes.

    python scripts/licenses.py <GStreamer SDK> <out>
"""
import json
import pathlib
import shutil
import subprocess
import sys

# The packages of the libraries that `pack` takes along.
MEDIA = """
bzip2 cairo curl dav1d expat ffmpeg flac fontconfig freetype fribidi glib graphene
gst-plugins-bad-1.0 gst-plugins-base-1.0 gst-plugins-rs gstreamer-1.0 harfbuzz libffi
libjpeg-turbo libnice libogg libpng libpsl libsoup libsrtp libtheora libvorbis libvpx
libxml2 mpg123 nghttp2 openh264 openssl opus orc pango pcre2 pixman proxy-libintl
soundtouch sqlite3 webrtc-audio-processing zlib
""".split()

NOTICE = """Wisp 以 Mozilla Public License 2.0 授權，條款在 wisp.txt。
原始碼：https://github.com/T5A111/Wisp

Wisp 使用的元件
================

Wisp 包含下列元件，各自依照其授權條款提供。條款全文在這個資料夾。

Servo（網頁引擎）　Mozilla Public License 2.0
    Wisp 修改過部分檔案。Wisp 使用的 Servo 原始碼與修改過的檔案在
    https://github.com/servo/servo 與 https://github.com/T5A111/Wisp （vendor 資料夾）。
Rust 套件　MIT、Apache-2.0、BSD、MPL-2.0 等
    清單與條款在 rust.txt。
GStreamer、FFmpeg 與相關程式庫（影音播放）　LGPL 2.1 以上及各自的條款
    條款在 media 資料夾。這些程式庫是獨立的 DLL，可以換成相容的版本。
    原始碼：https://gstreamer.freedesktop.org/src/ 與 https://ffmpeg.org/ ，
    建置方式：https://gitlab.freedesktop.org/gstreamer/cerbero 。
    沒有包含 x264 與 x265。
Microsoft Visual C++ 執行階段　Microsoft 的可轉散發條款
EasyList（廣告規則）　GPL 3 或 CC BY-SA 3.0 以上
    安裝檔不包含它。Wisp 會直接從 https://easylist.to 下載。
"""


def main(sdk, out):
    out = pathlib.Path(out)
    if out.exists():
        shutil.rmtree(out)
    media = pathlib.Path(sdk, "share", "licenses")
    for name in MEDIA:
        shutil.copytree(media / name, out / "media" / name)
    wisp = pathlib.Path(__file__).resolve().parent.parent / "LICENSE"
    shutil.copyfile(wisp, out / "wisp.txt")
    (out / "NOTICE.txt").write_text(NOTICE, encoding="utf-8")

    def cargo(*args):
        return subprocess.run(
            ["cargo", *args, "--offline", "--locked"],
            check=True, capture_output=True, encoding="utf-8",
        ).stdout

    target = "x86_64-pc-windows-msvc"
    tree = cargo("tree", "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    data = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", target))
    texts, lines, bare = {}, [], []
    for package in sorted(data["packages"], key=lambda p: (p["name"], p["version"])):
        name = f"{package['name']} {package['version']}"
        if package["name"] == "wisp" or (package["name"], "v" + package["version"]) not in used:
            continue
        terms = package["license"] or package["license_file"] or "?"
        lines.append(f"{name}　{terms}　{package['repository'] or ''}".rstrip("　"))
        folder = pathlib.Path(package["manifest_path"]).parent
        found = [
            path for path in folder.iterdir()
            if path.is_file()
            and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))
        ]
        if not found:
            bare.append(f"{name}: {terms}")
        for path in sorted(found):
            text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            texts.setdefault(text, []).append(name)
    if len(lines) < 100:
        raise SystemExit(f"only {len(lines)} packages were found")
    with open(out / "rust.txt", "w", encoding="utf-8") as file:
        file.write("\n".join(lines) + "\n")
        for text, names in texts.items():
            file.write("\n" + "=" * 78 + "\n" + ", ".join(names) + "\n\n" + text + "\n")
    print(f"{len(lines)} packages, {len(texts)} texts, {len(bare)} without a text of their own")


main(*sys.argv[1:])
