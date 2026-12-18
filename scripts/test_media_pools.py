"""Offline checks. No browser, SDK, or Cargo invocation."""
import unittest
from contextlib import redirect_stdout
from io import StringIO

from media_pools import check_recovery, memory_report, pool_lifetimes


class MediaDiagnostics(unittest.TestCase):
    def test_delayed_release_and_address_reuse(self):
        player = """gst_play_main:<play0> Starting main thread
gst_buffer_pool_init:<GstBufferPool@00AB> created
gst_play_finalize:<play0> Finalizing
gst_buffer_pool_finalize:<renamed> 00AB finalize
"""
        self.assertEqual(pool_lifetimes(player * 2), (2, 2, 1, 0, [0, 0], [1, 1]))
        self.assertEqual(pool_lifetimes(player.split("gst_buffer_pool_finalize")[0])[3], 1)

    def test_unbalanced_pool(self):
        with self.assertRaises(ValueError):
            pool_lifetimes("gst_buffer_pool_finalize:<pool> 00AB finalize")

    def test_recovery_is_per_stream(self):
        start = "WISP49 publish 21\n" + "WISP49 acquire 21 native=1\n" * 12
        fallback = "WISP49 fallback 21\n" + "WISP49 acquire 21 native=0\n" * 3
        new = "WISP49 publish 22\nWISP49 acquire 22 native=1\n"
        check_recovery(start + fallback + new)
        with self.assertRaises(ValueError):
            check_recovery(start + fallback + "WISP49 acquire 21 native=1\n" + new)
        with self.assertRaises(ValueError):
            check_recovery(start + fallback + new.replace("native=1", "native=0"))

    def test_idle_series(self):
        log = "\n".join(
            f"MediaMemory {label} rss_bytes={n * 2**20} private_bytes=10 handles=4 threads=1"
            for n, label in enumerate(["close 1", "close 2", "idle 5s", "idle 15s", "idle 30s"])
        )
        output = StringIO()
        with redirect_stdout(output):
            memory_report(log, 2, True)
        self.assertIn("close 2 -> idle 30s: RSS +3.00 MiB", output.getvalue())
        with self.assertRaises(ValueError):
            memory_report(log.replace("idle 15s", "idle 5s"), 2, True)


if __name__ == "__main__":
    unittest.main()
