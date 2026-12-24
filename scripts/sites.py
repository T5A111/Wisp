"""Open each site of tests/sites.tsv once in Wisp and once in Chrome, for comparison by eye.

    python scripts/sites.py [name ...] [--no-chrome]

Build the test program first: cargo test --release --bin wisp --no-run
Both start with an empty profile, four sites at a time. Nothing is typed or clicked.
target/sites has a picture of each pair, Wisp on the left, and <name>.log with the errors.
"""
import argparse
import concurrent.futures
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

from PIL import Image

from phase16 import GSTREAMER, ROOT, program

OUT = ROOT / "target/sites"
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"


def wisp(name, url, folder):
    env = {key: value for key, value in os.environ.items() if not key.startswith("WISP_")}
    env |= {
        "PATH": GSTREAMER + r"\bin;" + env["PATH"],
        "WISP_TEST_GL_ORDER": "1",
        "WISP_TEST_EXIT": "1",
        "WISP_SITE": name,
        "WISP_SITE_LINE": f"{name}\tview\t{url}",
        "WISP_SITE_OUT": str(folder),
        "WISP_TEST_DOWNLOADS": str(folder),
        "WISP_TEST_DB_11B": str(folder / "tabs.sqlite3"),
    }
    command = [program(), "phase16_site", "--ignored", "--nocapture"]
    with (OUT / f"{name}.log").open("wb") as out:
        try:
            subprocess.run(command, env=env, cwd=ROOT, stdout=out, stderr=out, timeout=75)
        except subprocess.TimeoutExpired:
            out.write(b"\nSITE\ttimeout\n")
    return (OUT / f"{name}.log").read_text("utf8", "replace").splitlines()


def chrome(url, folder, size):
    picture = folder / "chrome.png"
    command = [CHROME, "--headless=new", "--mute-audio", "--no-first-run", "--hide-scrollbars"]
    command += [f"--user-data-dir={folder / 'chrome'}", f"--screenshot={picture}", "--lang=zh-TW"]
    command += [f"--window-size={size[0]},{size[1]}", "--timeout=12000", url]
    try:
        subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
    except subprocess.TimeoutExpired:
        pass
    return picture


def one(name, url, compare):
    folder = pathlib.Path(tempfile.mkdtemp(prefix="wisp-sites-"))
    try:
        lines = wisp(name, url, folder)
        facts = next((line[6:] for line in lines if line.startswith("FACTS {")), None)
        result = next((line for line in lines if line.startswith("SITE\t")), "SITE\tended")
        troubles = sum(line.startswith("TROUBLE") and "blocked:" not in line for line in lines)
        facts = json.loads(facts) if facts else {}
        images = [folder / f"{name}-wisp.png"]
        if compare:
            size = facts.get("size", "1180x850@1").split("@")[0].split("x")
            images.append(chrome(url, folder, size))
        images = [Image.open(path).convert("RGB") for path in images if path.exists()]
        if images:
            pair = Image.new("RGB", (sum(i.width for i in images) + 8, max(i.height for i in images)), "red")
            x = 0
            for image in images:
                pair.paste(image, (x, 0))
                x += image.width + 8
            pair.save(OUT / f"{name}.png")
        keys = ("text", "links", "images")
        short = " ".join(f"{key} {facts.get(key)}" for key in keys)
        print(f"{name:10} {result.split(chr(9), 2)[-1]:14} {short} broken {len(facts.get('broken', []))} errors {troubles}  {facts.get('title', '')[:40]}", flush=True)
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main():
    sys.stdout.reconfigure(encoding="utf8")
    parser = argparse.ArgumentParser()
    parser.add_argument("names", nargs="*")
    parser.add_argument("--no-chrome", action="store_true")
    given = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    lines = (ROOT / "tests/sites.tsv").read_text("utf8").splitlines()
    sites = [line.split("\t") for line in lines]
    sites = [site for site in sites if not given.names or site[0] in given.names]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda site: one(*site, not given.no_chrome), sites))


if __name__ == "__main__":
    main()
