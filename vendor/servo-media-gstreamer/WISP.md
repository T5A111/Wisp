# Wisp GStreamer backend patch

Based on [Servo media/backends/gstreamer at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/media/backends/gstreamer), MPL-2.0. The manifest expands workspace dependencies at the same revision. The separate platform render crates remain upstream.

The seekable byte source in `source.rs` now uses `input_blocks.rs` and the existing locked `bytes` crate. Input vectors with capacity at most 64 KiB and at most twice the larger of the length and 4096 bytes are shared across immutable slices. Other inputs retain independent per-block storage to avoid pinning a large allocation for a tiny tail. A buffer retains its owner until GStreamer releases the last reference. The 4096-byte boundaries, offset calculation, seek checks, backpressure and decoder configuration are unchanged.

Run `cargo test --release --locked --bin wisp media_input_blocks` after loading the Windows development environment. It maps actual GStreamer buffers after the split iterator is dropped, checks pointer sharing, offsets, data and the bounded fallback, and releases the buffers in reverse order.
