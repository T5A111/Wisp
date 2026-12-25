# Wisp static AVIF support

This directory contains the four library source files from
[Servo components/pixels at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/pixels)
under [MPL 2.0](LICENSE). The local manifest resolves the original workspace
dependencies explicitly and enables image's avif-native feature.

Wisp modifies load_from_memory in lib.rs. For a primary ftyp brand of avif it
uses image's AvifDecoder and passes the decoder and original CORS status to
Servo's existing static image conversion. A 256 MiB limit applies to reported
output bytes after decoder construction. It does not bound the decoder's
internal AV1 allocations. On Windows, scripts/dev-env.ps1 exposes dav1d via
the GStreamer SDK. Keep its bin directory on PATH at runtime.

The script crate's picture source type list is unchanged. Review both that
list and load_from_memory when updating Servo. Remove the Cargo patch once
upstream can decode the static fixture and preserve fallback selection.

`ImageMetadata::only_ratio` marks an SVG file that has a `viewBox` and no size. vendor/servo-net sets it and
vendor/servo-layout reads it.

dark.rs: the colors of pages without a dark design, see ../../src/engine/dark.rs. ../servo-layout calls it while it draws.
