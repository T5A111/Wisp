# Wisp WebGL patch

Sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/webgl),
used through the root manifest's patch section. The manifest names its dependencies in full.

- webgl_thread.rs: all pages share the WebGL thread. A panic in one message no longer ends it,
  which made each later page with WebGL fail. The next message binds its context again.
- webgl_thread.rs, `driver_string`: the driver sometimes has no text for the vendor or the
  renderer. `glow` panics then. Now the context is bound once more, and the answer may be empty.

`vendor/servo-script/dom/webgl/webglrenderingcontext.rs` accepts that the thread gives no answer
when a context is made or its vendor is read.
