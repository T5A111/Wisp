"""Run the tasks of tests/phase16.tsv, each in a process of its own with an empty profile.

    python scripts/phase16.py [task ...] [--minutes N] [--sandbox]

Build the test program first: cargo test --release --bin wisp --no-run
Four tasks run at the same time. The long test "soak" only runs when it is named.
Logs and pictures go to target/phase16-<task>.
"""

import argparse
import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
GSTREAMER = r"C:\Program Files\gstreamer\1.0\msvc_x86_64"


SANDBOX = False


def program():
    found = (ROOT / "target/release/deps").glob("wisp-*.exe")
    return str(max(found, key=lambda path: path.stat().st_mtime))


def run(task, stage, folder, minutes):
    env = {name: value for name, value in os.environ.items() if not name.startswith("WISP_")}
    env |= {
        "PATH": GSTREAMER + r"\bin;" + env["PATH"],
        "GSTREAMER_1_0_ROOT_MSVC_X86_64": GSTREAMER,
        "WISP_TEST_FOCUS": "1",
        "WISP_TEST_GL_ORDER": "1",
        "WISP_TEST_EXIT": "1",
        "WISP_SITE": task,
        "WISP_SITE_STAGE": stage,
        "WISP_SITE_NOTE": str(folder / "note"),
        "WISP_SITE_MINUTES": str(minutes),
        "WISP_TEST_DOWNLOADS": str(folder / "downloads"),
        "WISP_TEST_DB_11B": str(folder / "tabs.sqlite3"),
        "WISP_SLEEP_SECONDS": "10" if task == "soak" else "2",
    }
    if stage:
        env["WISP_TEST_PROFILE_7B"] = str(folder / "profile")
    if SANDBOX:
        env |= {"WISP_SANDBOX": "1", "WISP_TEST_PROGRAM": str(ROOT / "target/release/wisp.exe")}
    limit = minutes * 60 + 300 if task == "soak" else 100
    command = [program(), "phase16_site", "--ignored", "--nocapture"]
    start = time.time()
    log = ROOT / f"target/phase16-{task}{stage}.log"
    with log.open("wb") as out:
        try:
            code = subprocess.run(
                command, env=env, cwd=ROOT, stdout=out, stderr=out, timeout=limit
            ).returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    lines = log.read_text("utf8", "replace").splitlines()
    result = [line for line in lines if line.startswith("SITE\t")]
    text = result[-1] if result else f"SITE\t{task}{stage}\tFAIL\tended with {code}"
    print(f"{text} ({time.time() - start:.0f}s)", flush=True)
    return "\tok\t" in text


def one(task, minutes):
    folder = pathlib.Path(tempfile.mkdtemp(prefix="wisp-phase16-"))
    (folder / "downloads").mkdir()
    try:
        stages = ["first", "second"] if task == "restart" else [""]
        return all([run(task, stage, folder, minutes) for stage in stages])
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main():
    sys.stdout.reconfigure(encoding="utf8")
    parser = argparse.ArgumentParser()
    parser.add_argument("tasks", nargs="*")
    parser.add_argument("--minutes", type=float, default=20)
    parser.add_argument("--sandbox", action="store_true", help="with sandboxed pages; build wisp.exe too")
    given = parser.parse_args()
    global SANDBOX
    SANDBOX = given.sandbox
    lines = (ROOT / "tests/phase16.tsv").read_text("utf8").splitlines()
    names = [line.split("\t")[0] for line in lines]
    tasks = given.tasks or [name for name in names if name != "soak"]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda task: one(task, given.minutes), tasks))
    print(f"{sum(results)} of {len(results)} tasks passed")
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
