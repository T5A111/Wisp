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

## Sandboxed pages

src/platform/windows/sandbox.rs starts the program again as an AppContainer without capabilities,
in a job and with mitigation policies, and lets both sides exchange handles. Upstream needs a page
that can open the browser with PROCESS_DUP_HANDLE, and such a page owns the browser.

- A page leaves the handles it sends in its own process. The browser (keeper) takes them there.
- For the handles it receives a page asks the keeper through a pipe of its own. It has to show the
  reading end of the channel, and only gets handles that wait in that channel.
- Handles in channels that no longer exist are closed when a page ends.
- Messages over 64 KB travel in shared memory instead of a second channel. Upstream blocks the
  sender for good when the receiver closes the first channel without reading the message.
- The size of shared memory is checked against the mapping, since it comes from the sender.

Nothing of this is active before `sandbox::keep` or `sandbox::enter`. `sandbox-test` checks it.

## A set of receivers can be dropped

A read that already ended cannot be canceled, but its packet still waits in the completion port.
Upstream released such a reader and then panicked over the packet. The set now waits for the packets
of all its readers.
