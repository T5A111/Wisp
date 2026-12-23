"""Install, start, update, roll back and remove Wisp, below a folder of its own.

    python tests/install.py <folder with the first installer> <second> <broken third> <video>

The folders come from `scripts/release.ps1 -Version … -Out …`. The broken one has a
program that ends at once. Nothing outside the test folder and its registry key changes.
"""
import ctypes
import functools
import http.server
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import winreg

first, second, third, video = map(pathlib.Path, sys.argv[1:5])
base = pathlib.Path(tempfile.mkdtemp(prefix="wisp-install-")).resolve()
root, served, data = base / "Wisp", base / "served", base / "data"
served.mkdir()
shutil.copy(video, served / ("video" + video.suffix))
key = rf"Software\WispSetupTest\{base.name}"
windows = os.environ["SystemRoot"]
seen, played, started = [], [], []


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        seen.append(self.path)
        if self.path == "/page":
            page = f"""<!doctype html><video src=video{video.suffix} muted autoplay loop></video><script>
            setInterval(()=>{{let v=document.querySelector('video');
            fetch('/at?'+v.currentTime+'&'+v.videoWidth)}},500)</script>""".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)
        elif self.path.startswith("/at?"):
            played.append(tuple(map(float, self.path[4:].split("&"))))
            self.send_response(204)
            self.end_headers()
        else:
            super().do_GET()


server = http.server.ThreadingHTTPServer(
    ("127.0.0.1", 0), functools.partial(Handler, directory=served)
)
threading.Thread(target=server.serve_forever, daemon=True).start()
url = f"http://127.0.0.1:{server.server_port}"

# What a computer without any development tools offers.
clean = {k: v for k, v in os.environ.items() if k.upper() in {
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP", "USERPROFILE", "APPDATA",
    "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "COMSPEC", "USERNAME", "COMPUTERNAME",
    "HOMEDRIVE", "HOMEPATH", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS",
}}
clean |= {
    "PATH": rf"{windows}\System32;{windows}", "WISP_SETUP_TEST": str(base),
    "WISP_DATA": str(data), "WISP_UPDATE_URL": url,
}
begin = time.time()


def say(text):
    print(f"{time.time() - begin:6.1f}  {text}", flush=True)


def until(what, check, limit=45):
    end = time.time() + limit
    while not (result := check()):
        assert time.time() < end, f"timeout: {what}"
        time.sleep(0.1)
    say(what)
    return result


def state():
    text = (root / "state.txt").read_text()
    return dict(line.split("=") for line in text.split() if "=" in line)


def run(*args, **more):
    return subprocess.run(list(map(str, args)), env=clean, cwd=base, capture_output=True,
                          text=True, encoding="utf-8", timeout=100, **more)


def browsers():
    """The process ids of the browsers of this test, by their full path."""
    from ctypes import wintypes
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
    ids = (wintypes.DWORD * 8192)()
    size = wintypes.DWORD()
    ctypes.WinDLL("psapi").EnumProcesses(ids, ctypes.sizeof(ids), ctypes.byref(size))
    out = {}
    for process in ids[: size.value // 4]:
        handle = kernel.OpenProcess(0x1000, False, process)
        if handle:
            name, length = ctypes.create_unicode_buffer(1024), wintypes.DWORD(1024)
            if kernel.QueryFullProcessImageNameW(handle, 0, name, ctypes.byref(length)):
                path = pathlib.Path(name.value)
                if root in path.parents and path.parent != root:
                    out[process] = path
            kernel.CloseHandle(handle)
    return {p: path for p, path in out.items() if path.name.lower() == "wisp.exe"}


def modules(process):
    text = subprocess.run(
        ["powershell", "-NoProfile", "-Command", f"(Get-Process -Id {process}).Modules.FileName"],
        capture_output=True, text=True, encoding="utf-8", errors="replace").stdout
    return [pathlib.Path(line) for line in text.splitlines() if line.strip()]


def start(*args):
    process = subprocess.Popen([str(root / "Wisp.exe"), *args], env=clean, cwd=base)
    started.append(process)
    return process


def close():
    for process in browsers():
        subprocess.run(["taskkill", "/PID", str(process)], capture_output=True)
    until("closed", lambda: not browsers(), 20)


def offer(folder):
    for path in folder.iterdir():
        shutil.copy(path, served)


def key_exists():
    try:
        winreg.CloseKey(winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            key + r"\Software\Microsoft\Windows\CurrentVersion\Uninstall\Wisp"))
        return True
    except OSError:
        return False


def main():
    names = [next(f.glob("WispSetup-*.exe")).stem.split("-")[1] for f in (first, second, third)]
    one, two, bad = names
    done = run(next(first.glob("*.exe")), "--silent")
    assert done.returncode == 0, done.stderr
    say(f"installed {one}")
    assert state()["current"] == one and key_exists()
    assert (base / "Start" / "Wisp.lnk").exists() and (base / "Desktop" / "Wisp.lnk").exists()

    start(url + "/page")
    until("video plays", lambda: len(played) > 4 and played[-1][0] != played[-3][0] > 0
          and played[-1][1] > 0)
    until("proven", lambda: (root / "versions" / one / "ok").exists())
    process, program = next(iter(browsers().items()))
    assert program.parent.name == one
    loaded = modules(process)
    foreign = [p for p in loaded if root not in p.parents
               and not str(p).lower().startswith(windows.lower())]
    say(f"{len(loaded)} modules, not from Wisp or Windows: {[str(p) for p in foreign]}")
    assert len(loaded) > 50
    media = [p for p in loaded if p.name.lower().startswith(("gst", "avcodec", "avutil", "glib"))]
    assert media and all(root in p.parents for p in media)

    # A changed description must not install anything.
    offer(second)
    signature = served / "update.sig"
    good = signature.read_text()
    signature.write_text(("1" if good[0] == "0" else "0") + good[1:])
    until("asked for an update", lambda: "/update.sig" in seen)
    time.sleep(2)
    assert state()["current"] == one and not any("WispSetup" in p for p in seen)
    say("refused a wrong signature")
    signature.write_text(good)
    close()

    start(url + "/page")
    until(f"installed {two} in the background", lambda: state()["current"] == two, 60)
    assert next(iter(browsers().values())).parent.name == one
    # What the button for a restart does.
    old = next(iter(browsers()))
    start(f"--after={old}", url + "/page")
    time.sleep(1)
    assert len(browsers()) == 1
    close_only(old)
    until("the new version runs", lambda: any(
        p.parent.name == two for p in browsers().values()))
    until("proven", lambda: (root / "versions" / two / "ok").exists())

    offer(third)
    until_state = lambda: state()["current"] == bad
    close()
    seen.clear()
    start()
    until(f"installed the broken {bad}", until_state, 60)
    close()
    start()
    until("returned to the last version", lambda: state()["current"] == two and any(
        p.parent.name == two for p in browsers().values()))
    assert state()["broken"] == bad
    seen.clear()
    until("asked again", lambda: "/update.sig" in seen, 40)
    time.sleep(3)
    assert not any("WispSetup" in p for p in seen) and state()["current"] == two
    say("did not take the broken version again")

    busy = run(root / "Wisp.exe", "--uninstall", "--silent")
    say(f"remove while open: {busy.returncode} {busy.stderr.strip()}")
    assert busy.returncode != 0 and (root / "versions" / two / "wisp.exe").exists() and key_exists()
    close()
    done = run(root / "Wisp.exe", "--uninstall", "--silent")
    assert done.returncode == 0, done.stderr
    until("removed", lambda: not root.exists(), 20)
    assert not key_exists() and not (base / "Start" / "Wisp.lnk").exists()
    assert not (base / "Desktop" / "Wisp.lnk").exists()
    assert any(data.rglob("*.sqlite*"))
    say("the user's data is still there. passed")


def close_only(process):
    subprocess.run(["taskkill", "/PID", str(process)], capture_output=True)


try:
    main()
except BaseException:
    if root.exists():
        print(state(), [str(p.relative_to(root)) for p in root.glob("versions/*")], seen[-9:])
    raise
finally:
    for process in browsers():
        subprocess.run(["taskkill", "/F", "/PID", str(process)], capture_output=True)
    time.sleep(1)
    subprocess.run(["reg", "delete", rf"HKCU\{key}", "/f"], capture_output=True)
    shutil.rmtree(base, ignore_errors=True)
