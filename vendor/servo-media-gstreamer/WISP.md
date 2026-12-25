# Wisp GStreamer backend patch

Based on [Servo media/backends/gstreamer at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/media/backends/gstreamer), MPL-2.0. The manifest expands workspace dependencies at the same revision. The separate platform render crates remain upstream.

The seekable byte source in `source.rs` now uses `input_blocks.rs` and the existing locked `bytes` crate. Input vectors with capacity at most 64 KiB and at most twice the larger of the length and 4096 bytes are shared across immutable slices. Other inputs retain independent per-block storage to avoid pinning a large allocation for a tiny tail. A buffer retains its owner until GStreamer releases the last reference. The 4096-byte boundaries, offset calculation, seek checks, backpressure and decoder configuration are unchanged.

Run `cargo test --release --locked --bin wisp media_input_blocks` after loading the Windows development environment. It maps actual GStreamer buffers after the split iterator is dropped, checks pointer sharing, offsets, data and the bounded fallback, and releases the buffers in reverse order.

`player.rs` keeps the position at the end of a finished video. Servo pauses the player there, and GstPlay answers that pause by rewinding, which made `ended` false. The pause and any rate change are held until the next seek. The position is reported every 100 ms instead of 500 ms.

`registry_scanner.rs` no longer claims HLS. The source hands GStreamer bytes without an address, so a playlist can never fetch its segments.

Run `cargo test --release --locked --bin wisp phase13 -- --ignored --nocapture` for playback, seeking, replay and playlists.

`media_source.rs` plays the data of a page through one `appsrc` per track. GStreamer only decodes. Its own `mse` library ignores the timestamp offset, does not replace overlapping data and could not play WebM. A thread stops the clock when less than 0.1 seconds are left and lets it go on at 0.3 seconds.

`lib.rs` prefers the Direct3D 11 decoders. The Direct3D 12 decoders of GStreamer 1.28.9 deadlock at times when a video starts: the decoding thread and the thread that shows pictures wait for each other, and stopping the player then blocks the page. Check this again before removing it.

GstPlay seeks after the pipeline is paused, for which every sink needs a picture or sound from the old position. A page that removes this data at once left the seek waiting for good. `push_seek` in `player.rs` seeks the pipeline itself after 250 ms.

Run `cargo test --release --locked --bin wisp streaming -- --ignored --nocapture --skip streaming_site`.

Sandboxed pages only read the list of plugins (`GST_REGISTRY_UPDATE=no`). `lib.rs` waits up to 20 seconds
for the browser to write it the first time.

lib.rs: a page that finds no list of plugins after 20 seconds looks at the plugins itself. That is slow, but better than no video.
