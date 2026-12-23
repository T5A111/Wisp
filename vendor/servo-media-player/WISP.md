# Wisp video frame ownership

Source: [Servo components/media/player at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/media/player), MPL-2.0.
The standalone manifest resolves workspace dependencies at the same Servo revision.

In video.rs, a raw frame owns its pixels via Arc<Vec<u8>>. Once conversion
succeeds, the producer buffer can be released. The Windows GStreamer backend
copies tightly packed BGRA or repacks padded rows in render.rs. It still
performs this copy. Both texture variants keep the producer alive because
an integer texture name alone cannot own the underlying GPU storage.

Run `cargo test --release --offline --locked -p servo-media-player --lib`
from the Wisp root. When updating Servo, review the Buffer implementations,
especially any new variant or change to raw pixel ownership.

# Media Source engine

`mse/` stores what a page appends, without any dependency on GStreamer. `mp4.rs` and `webm.rs` read
fragmented files, `mod.rs` follows the coded frame processing of the specification: timestamp offset,
append window, sequence mode, replacement of overlapping frames, removal and buffered ranges.

- The script thread writes and the player reads the same `MediaSourceData`.
- Above 40 MiB, data more than 20 seconds behind the position is dropped. At 128 MiB of video or 16 MiB of
  sound an append fails with `QuotaExceededError`, after which pages remove data themselves.
- WebM has millisecond times. An overlap of up to 2 ms or a quarter of a frame does not remove the next one.

## Sound of a page

sound.rs knows which pages play something with sound and can silence a whole page. The page cannot
see that it is silenced. tab_sound covers it.

WISP_TEST_QUIET keeps every source in sound.rs silent, for the desktop tests.
