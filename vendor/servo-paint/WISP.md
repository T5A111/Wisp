# Wisp Servo paint patch

Source: [Servo components/paint at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/paint), MPL-2.0. The manifest expands Servo workspace dependencies at that revision.

- `painter.rs` adds an opt-in 1024 px glyph atlas and combines WebRender backend and renderer allocation counters on explicit memory reports. The OpenGL renderer has no SWGL context.
- `paint.rs` exposes separate `wr-gpu` counters. They estimate logical resource sizes and must not be added to process RSS.
- For upgrades, compare the texture cache configuration and memory report sources with the locked WebRender version before reapplying these two changes.
- `painter.rs` takes the frames of WebRender after 30 of them were not painted. WebRender keeps each one until the next paint, which never comes while a page is hidden.
