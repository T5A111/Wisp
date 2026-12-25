# Wisp script bindings

Based on [Servo components/script_bindings at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/script_bindings), MPL-2.0. The manifest expands workspace dependencies at the same revision. The benchmarks are left out.

New interfaces, implemented in [servo-script](../servo-script/WISP.md):

- `MediaSource.webidl`, `SourceBuffer.webidl`, `SourceBufferList.webidl`. `URL.createObjectURL` and `srcObject` accept a `MediaSource`.
- `MediaCapabilities.webidl` with `navigator.mediaCapabilities.decodingInfo`.
- `VideoPlaybackQuality.webidl` with `getVideoPlaybackQuality`.

`codegen/Bindings.conf` lists their methods that need a context. Remove this override when upstream has these interfaces.

webidls/Selection.webidl has `modify`, which editors of web pages use. See vendor/servo-script/WISP.md.

settings_stack.rs: a panic that waits below the script engine goes on when the outermost script ends. See "Pages that crash" in vendor/servo-script/WISP.md.

webidls/SVGGeometryElement.webidl has `getTotalLength` and `getPointAtLength`.

webidls/CSSScopeRule.webidl is new.

The WebIDL of IndexedDB, Cache, CacheStorage and service workers belongs to ../servo-script. codegen.py: a method that is
named like a keyword of Rust (`match`) and returns a promise.
