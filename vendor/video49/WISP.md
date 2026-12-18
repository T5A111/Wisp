# Windows HTML video experiment

These MPL-2.0 diffs target the Servo revision pinned in Wisp's Cargo.toml
and the local servo-media-player fork. The isolated build uses an offline
copy of four crates in target/video49. It never edits Cargo checkouts.
The desktop test harness in target/video49-runtime is separate from wisp.exe.

The following build instructions are for future use once Windows executable
builds resume. For offline checks now, run `python -B scripts/test_media_pools.py`
or read an existing trace with `python -B scripts/media_pools.py <trace.gst>`.

```powershell
. .\scripts\dev-env.ps1 -RuntimeDir "$PWD\target\video49-runtime"
python scripts/servo-video.py
python scripts/media-test.py --format mp4 --runtime-test target/video49-runtime/wisp-video.exe --video-route shared
```

Use `webm` for VP8. The `upload` route forces CPU readback and GL upload.
The `switch` route simulates a failed WGL import after 12 attempts. It
requires the same live decoder and readable surface. It cannot simulate
device removal. Inspect target/media-test/*-painter.log for individual IDs.

Phase 4.6A-10 adds `--video-route recover` to fail the thirteenth import once.
That stream should continue uploading, while the next stream retries sharing.
Use `--cycles 20 --settle --trace-pools` for a longer series with private
bytes, working set, handle and thread counts. The final samples follow the
last close measurement by 5, 15 and 30 seconds. Both extensions require the
updated test harness and cannot be validated with the 4.6A-9 binary.

The backend negotiates BGRA D3D11Memory through a converter and uploader.
The HTML media renderer publishes the latest sample for each stream and
size. The upper half of the external ID space is reserved in this isolated
build. Painter takes a sample reference before leaving the registry mutex.
The render thread owns all WGL leases, including nested locks. A reset
removes the registry entry without invalidating a live lease. A late lock
gets an invalid source. Canvas snapshots use the deferred reader.

This assumes one process. It does not guarantee GPU-only decoding or
eliminate GPU format conversion. A failed upload can still produce an
invalid external image. Failure to unlock or unregister terminates the test
process to avoid recycling a resource still owned by the driver. Do not
enable this in a distributed build before device-loss recovery and long-run
memory behavior are verified.
