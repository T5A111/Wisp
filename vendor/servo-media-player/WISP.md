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
