"""Run the desktop tests, each in a process of its own, several at the same time.

    python scripts/desktop_tests.py [name ...] [--focus]

Build them first: cargo test --release --no-run. Without names all tests run that need
no other files. Those that need the keyboard focus only run with --focus or by name,
one after the other: leave the computer alone meanwhile. The output of a test is in
target/test-<name>.log. The tests make no sound. With WISP_TEST_SOUND=1 in the environment
tab_sound plays a quiet tone and measures it. The public sites are tested by scripts/phase16.py.
"""
import argparse
import concurrent.futures
import os
import subprocess
import sys
import time

from phase16 import GSTREAMER, ROOT, program

TESTS = """
phase11b_hibernation_and_recovery phase11c_login phase11c_storage phase11d_files
phase12_permissions phase12_certificates phase12_site_data phase13_media_mp4
phase13_media_webm phase13_playlist phase14_network phase14_passwords phase14_pdf
phase14_print streaming_mp4 streaming_webm streaming_support streaming_again_mp4
streaming_again_webm profile_roundtrip_7b users_and_backups settings_page library_pages
crashed_page copied_formats system_clipboard replaced_load pages_together site_report last_tabs links_from_outside paused_download tab_sound icon_colors site_findings dark_pages user_scripts offline_pages translation display_and_fonts
masks
""".split()
FOCUS = "phase13_fullscreen window_restore phase11c_input composition".split()
# Parts of a larger test.
SANDBOX = False
PARTS = {
    "masks": ("render_scroll_resize", "WISP_TEST_MASK45"),
    "composition": ("render_scroll_resize", "WISP_TEST_IME"),
}


def run(name):
    test, part = PARTS.get(name, (name, None))
    env = {key: value for key, value in os.environ.items() if not key.startswith("WISP_") or key == "WISP_TEST_SOUND"}
    env |= {
        "PATH": GSTREAMER + r"\bin;" + env["PATH"],
        "GSTREAMER_1_0_ROOT_MSVC_X86_64": GSTREAMER,
        "WISP_TEST_GL_ORDER": "1",
        "WISP_TEST_EXIT": "1",
    }
    if SANDBOX:
        env |= {"WISP_SANDBOX": "1", "WISP_TEST_PROGRAM": str(ROOT / "target/release/wisp.exe")}
    if part:
        env[part] = "1"
    log = ROOT / f"target/test-{name}{'-sandbox' if SANDBOX else ''}.log"
    start = time.time()
    with log.open("wb") as out:
        child = subprocess.Popen(
            [program(), test, "--ignored", "--nocapture"], env=env, cwd=ROOT, stdout=out, stderr=out
        )
        try:
            code = child.wait(90)
        except subprocess.TimeoutExpired:
            code = "timeout"
            # Some tests start others.
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(child.pid)], capture_output=True)
    text = log.read_text("utf8", "replace")
    if code == 0 and "running 1 test" not in text:
        code = "no such test"
    good = code == 0
    print(f"{'ok' if good else 'FAIL'}\t{name} ({time.time() - start:.0f}s)", flush=True)
    if not good:
        print(f"\t{code}\n\t" + "\n\t".join(text.strip().splitlines()[-6:]), flush=True)
    return good


def main():
    sys.stdout.reconfigure(encoding="utf8")
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("names", nargs="*")
    parser.add_argument("--focus", action="store_true")
    parser.add_argument("--sandbox", action="store_true", help="with sandboxed pages; build wisp.exe too")
    given = parser.parse_args()
    global SANDBOX
    SANDBOX = given.sandbox
    names = given.names or ([] if given.focus else TESTS)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        results = list(pool.map(run, [name for name in names if name not in FOCUS]))
    alone = [name for name in names if name in FOCUS] or (FOCUS if given.focus else [])
    results += [run(name) for name in alone]
    print(f"{sum(results)} of {len(results)} tests passed")
    return not all(results)


if __name__ == "__main__":
    sys.exit(main())
