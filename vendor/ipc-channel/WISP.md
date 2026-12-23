# ipc-channel 0.23.2 for Wisp

Source is the Cargo registry release of ipc-channel 0.23.2 (MIT OR Apache-2.0). Benches, tests, the
test helper binary and development dependencies are omitted. Cargo uses this copy through the root
manifest's crates.io patch.

## Handles sent in a message are released

src/platform/windows/mod.rs, `recover_handles`: on Windows the sender duplicates every handle into
the target process, and the receiver duplicated it once more without closing the first one. Every
channel sent through another channel therefore stayed open for good, with a 68 KB read buffer in the
router, and shared memory sent in a message was never released. Each request with a body lost one
channel this way. The receiver now closes the first handle while duplicating it.
