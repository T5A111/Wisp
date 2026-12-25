# Wisp hidden tab collection

Production sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/constellation)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies and pins
sibling Servo crates to the same commit.

constellation.rs collects the script heap of a WebView once it has been hidden
for ten seconds. SpiderMonkey collects when allocation passes a threshold, which
a throttled page may not reach, so garbage from page load otherwise stays.
Showing the WebView cancels the pending collection. An event loop that also runs
a visible page is skipped. The deadline is part of the existing select call, so
there is no polling while nothing is pending.

Remove this override when upstream collects hidden documents, or exposes a way
for the embedder to request it per WebView.

WISP_PRIVATE makes every new page private, which Servo supports internally but
does not expose. Local storage, session storage, cookies and the HTTP cache of
private pages stay in memory. Private windows set it before Servo starts.

WISP_INTERRUPT_SCRIPT is called after a script thread got a message that closes or
replaces a page. The function comes from servo-script, which this crate cannot name.

A crash page gets a new event loop, since the one of its site is the one that ended. It is not sandboxed:
the page that is loaded from it would inherit that and run no scripts.

sandboxing.rs starts pages through `ipc_channel::sandbox` when Wisp isolates them, and process_manager.rs
ends them. A page that cannot start is tried four times and then fails alone. Upstream panicked, which
ended the whole browser.

A reload goes to the pending page if the active one is gone. That is the crash page, which may already
be visible before it is active.

An address that the user enters takes the place of a page that is still loading, also of the first page of
a WebView. Upstream ignored the new address until the server of the old one had answered.

constellation.rs: starts the manager of the service workers of an origin when there is something for it to do, in a process
of its own if pages have one, and ends it when it has been idle.
