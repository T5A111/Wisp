"""Memory and CPU of the real program with and without sandboxed pages, by thread.

Opens the same public pages in two new empty profiles at the same time, about a minute.
Ends only what it started. Build wisp.exe first.
"""

import collections
import ctypes as C
import os
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes as W
from pathlib import Path

EXE = Path(__file__).resolve().parent.parent / "target/release/wisp.exe"
PAGES = """https://zh.wikipedia.org/wiki/Rust https://developer.mozilla.org/en-US/docs/Web/CSS/flex
https://github.com/rust-lang/rust https://news.ycombinator.com/ https://www.mozilla.org/en-US/""".split()

k = C.WinDLL("kernel32")
u = C.WinDLL("user32")
for name in "CreateToolhelp32Snapshot OpenProcess OpenThread".split():
    getattr(k, name).restype = C.c_void_p
k.CloseHandle.argtypes = [C.c_void_p]


class Process(C.Structure):
    _fields_ = [("size", W.DWORD), ("a", W.DWORD), ("pid", W.DWORD), ("heap", C.c_size_t), ("b", W.DWORD),
                ("threads", W.DWORD), ("parent", W.DWORD), ("c", C.c_long), ("d", W.DWORD), ("exe", C.c_wchar * 260)]


class Thread(C.Structure):
    _fields_ = [(n, W.DWORD) for n in ("size", "a", "tid", "pid", "b", "c", "d")]


class Memory(C.Structure):
    _fields_ = [("size", W.DWORD), ("faults", W.DWORD), ("values", C.c_size_t * 11)]


def listed(flag, kind, first, following):
    snapshot = C.c_void_p(k.CreateToolhelp32Snapshot(flag, 0))
    entry = kind()
    entry.size = C.sizeof(kind)
    more = first(snapshot, C.byref(entry))
    while more:
        yield entry
        more = following(snapshot, C.byref(entry))
    k.CloseHandle(snapshot)


def times(call, handle):
    t = [C.c_uint64() for _ in range(4)]
    return (t[2].value + t[3].value) / 1e7 if call(handle, *map(C.byref, t)) else 0


def measure(main):
    pids = [main] + [p.pid for p in listed(2, Process, k.Process32FirstW, k.Process32NextW)
                     if p.parent == main and p.exe == "wisp.exe"]
    cpu = memory = 0
    for pid in pids:
        handle = C.c_void_p(k.OpenProcess(0x1000, 0, pid))
        about = Memory(size=C.sizeof(Memory))
        k.K32GetProcessMemoryInfo(handle, C.byref(about), about.size)
        memory += about.values[9] / 2**20
        cpu += times(k.GetProcessTimes, handle)
        k.CloseHandle(handle)
    names = collections.Counter()
    for t in listed(4, Thread, k.Thread32First, k.Thread32Next):
        if t.pid in pids:
            handle = C.c_void_p(k.OpenThread(0x0800, 0, t.tid))
            text = C.c_wchar_p()
            k.GetThreadDescription(handle, C.byref(text))
            label = (text.value or "?").rstrip("0123456789#(), ")
            names["main " * (t.pid == main) + label] += times(k.GetThreadTimes, handle)
            k.CloseHandle(handle)
    return len(pids), memory, cpu, names


def windows(pid):
    found = []

    @C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
    def look(window, _):
        owner = W.DWORD()
        u.GetWindowThreadProcessId(window, C.byref(owner))
        if owner.value == pid and u.IsWindowVisible(window):
            found.append(window)
        return True

    u.EnumWindows(look, 0)
    return found


def run(mode, out):
    with tempfile.TemporaryDirectory(prefix="wisp-cost-", ignore_cleanup_errors=True) as data:
        env = os.environ | {"WISP_DATA": data, "WISP_TEST_QUIET": "1"}
        env["WISP_SANDBOX"] = str(int(mode == "sandbox"))
        lines = [f"== {mode}"]
        main = subprocess.Popen([EXE, PAGES[0]], env=env)
        try:
            time.sleep(14)
            lines.append("1 page:  %d processes, %.0f MB, %.1f s CPU" % measure(main.pid)[:3])
            for page in PAGES[1:]:
                subprocess.run([EXE, page], env=env, timeout=20)
                time.sleep(2)
            time.sleep(14)
            count, memory, cpu, names = measure(main.pid)
            lines.append(f"{len(PAGES)} pages: {count} processes, {memory:.0f} MB, {cpu:.1f} s CPU")
            time.sleep(8)
            lines.append(f"idle: {(measure(main.pid)[2] - cpu) / 8:.1%} of a core")
            lines += [f"  {seconds:5.1f} {name}" for name, seconds in names.most_common(16)]
            lines.append(f"  {cpu - sum(names.values()):5.1f} ended threads")
        finally:
            for window in windows(main.pid):
                u.PostMessageW(window, 0x10, 0, 0)
            try:
                main.wait(8)
            except subprocess.TimeoutExpired:
                lines.append("did not close by itself")
                main.kill()
        out[mode] = "\n".join(lines)


if __name__ == "__main__":
    out = {}
    modes = sys.argv[1:] or ["normal", "sandbox"]
    runs = [threading.Thread(target=run, args=(mode, out)) for mode in modes]
    for one in runs:
        one.start()
    for one in runs:
        one.join()
    print("\n".join(out[mode] for mode in modes))
