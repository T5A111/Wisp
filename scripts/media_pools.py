"""Summarize GStreamer bufferpool:7,basesink:6 traces from media-test.py."""
from collections import Counter
from pathlib import Path
import re
from statistics import median
import sys


def check_recovery(events):
    first = re.search(r"WISP49 publish (\d+)", events)
    modes = re.findall(r"WISP49 acquire (\d+) native=([01])", events)
    if not first or re.findall(r"WISP49 fallback (\d+)", events) != [first[1]]:
        raise ValueError("Expected one fallback on the initial stream")
    initial = "".join(mode for stream, mode in modes if stream == first[1])
    later = "".join(mode for stream, mode in modes if stream != first[1])
    if not re.fullmatch("1{12}0{2,}", initial) or not re.fullmatch("1+", later):
        raise ValueError("Expected sticky fallback followed by a fresh stream with native import")


def memory_report(text, cycles, settle):
    records = re.findall(
        r"^MediaMemory (close \d+|idle \d+s) rss_bytes=(\d+) private_bytes=(\d+) handles=(\d+) threads=(\d+)",
        text, re.MULTILINE)
    labels = [f"close {i}" for i in range(1, cycles + 1)]
    if settle:
        labels.extend(["idle 5s", "idle 15s", "idle 30s"])
    if [row[0] for row in records] != labels:
        raise ValueError("Missing or unordered MediaMemory samples. Check the test binary version.")
    for start, end in [(0, cycles - 1)] + ([(cycles - 1, -1)] if settle else []):
        first, last = records[start], records[end]
        rss, private, handles, threads = (int(b) - int(a) for a, b in zip(first[1:], last[1:]))
        print(f"{first[0]} -> {last[0]}: RSS {rss / 2**20:+.2f} MiB, "
              f"private {private / 2**20:+.2f} MiB, handles {handles:+}, threads {threads:+}")


def pool_lifetimes(log):
    # A pool can change its name and a later pool can reuse the same address.
    # Match each instance in order, not just aggregate counts by display name.
    live = set()
    at_start = []
    at_finalize = []
    created = finalized = peak = 0
    for line in log.splitlines():
        if "gst_play_main:" in line and "Starting main thread" in line:
            at_start.append(len(live))
        elif "gst_play_finalize:" in line and "Finalizing" in line:
            at_finalize.append(len(live))
        elif "gst_buffer_pool_init:" in line:
            match = re.search(r"gst_buffer_pool_init:<[^>]*@((?:0x)?[\da-fA-F]+)> created", line)
            if not match:
                raise ValueError(f"Unknown buffer pool creation record: {line}")
            address = int(match[1], 16)
            if address in live:
                raise ValueError("Repeated buffer pool creation without finalization")
            live.add(address)
            created += 1
            peak = max(peak, len(live))
        elif "gst_buffer_pool_finalize:" in line:
            match = re.search(r"gst_buffer_pool_finalize:<[^>]+> ((?:0x)?[\da-fA-F]+) finalize", line)
            if not match or int(match[1], 16) not in live:
                raise ValueError(f"Unmatched buffer pool finalization: {line}")
            live.remove(int(match[1], 16))
            finalized += 1
    return created, finalized, peak, len(live), at_start, at_finalize


def report(log):
    created, finalized, peak, remaining, at_start, at_finalize = pool_lifetimes(log)
    print(f"Pools: created={created} finalized={finalized} peak={peak} outstanding={remaining}")
    if created and at_start:
        print(f"Live pools at player start: {at_start}, at finalization: {at_finalize}")
    # Names can be reused across the five sequential players. Only count
    # allocations while that pool's current negotiated format is BGRA.
    bgra = set()
    allocations = Counter()
    # The first player runs continuously before the background-pause test.
    # Measure previous-buffer return relative to the next sink render call.
    previous = pending = None
    delays = []
    for line in log.splitlines():
        if "<appsink0> rendering object " in line or "default_release_buffer:" in line:
            stamp = re.match(r"(\d+):(\d+):(\d+\.\d+)", line)
            if not stamp:
                continue
            h, m, s = stamp.groups()
            now = int(h) * 3600 + int(m) * 60 + float(s)
            if "<appsink0> rendering object " in line:
                current = line.split("rendering object ", 1)[1].split()[0]
                pending = (previous, now) if previous != current else None
                previous = current
            elif pending and pending[0] and "released buffer " + pending[0] + " " in line:
                if any(f"<{pool}>" in line for pool in bgra):
                    delays.append((now - pending[1]) * 1000)
                pending = None
        event = re.search(r"(default_set_config|do_alloc_buffer|gst_buffer_pool_finalize):<([^>]+)>", line)
        if not event:
            continue
        action, pool = event.groups()
        if action == "do_alloc_buffer":
            if pool in bgra and "allocated buffer " in line:
                allocations[pool] += 1
        elif action == "default_set_config" and "BGRA" in line:
            bgra.add(pool)
        else:
            bgra.discard(pool)
    print("BGRA pool allocation events:", dict(allocations) or "unobserved")
    if delays:
        print(f"appsink0 previous BGRA return after next render: median {median(delays):.3f} ms (n={len(delays)})")


if __name__ == "__main__":
    for name in sys.argv[1:]:
        print(name)
        report(Path(name).read_text(encoding="utf-8", errors="replace"))
