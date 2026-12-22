# Wisp SVG viewport patch

This directory contains the production sources and resources of
[servo-net de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/net)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies,
pins sibling Servo crates to the same commit and adds svgtypes 0.16.2.
Upstream tests and dev dependencies remain in the upstream repository.

In image_cache.rs, parse the XML once using usvg 0.50's options and pass
the document to Tree::from_xmltree. Retain only viewBox dimensions and
aspect ratio settings alongside the cached tree. At raster time compose
the destination viewBox mapping with the inverse intrinsic mapping.
The existing clipping, allocation limits and cache keys still apply.
The XML lives through tree conversion and may increase peak decode memory.
SVGs without a valid viewBox or with an explicit root transform attribute
keep Servo's original mapping. CSS root transforms need separate testing.

The connector and DevTools-related changes are scoped lint expectations
for upstream code compiled as a local package. They retain the original
TLS provider selection and request processing.

On upgrade compare the upstream rasterizer and usvg parser options again.
Remove this override once upstream passes tests/phase45a.html including
alignment, intentional stretching, intrinsic padding and external images.

Phase 9F adds a per-pipeline static raster reuse index in raster_reuse.rs.
Only fully received, CORS-safe, byte-identical sources with matching requesting
origin and CORS setting can share immutable RGBA pixel storage. No lookup
before network completion, no shared WebRender key, no SVG or animated records.
The FIFO holds at most 32 encoded buffers and 256 KiB of buffer capacity.
Decoded bytes are weak references. Normal cache clearing drops the index.
Content-Length reservations start at most at 256 KiB and grow with real data.
The diagnostic-only counters separate avoided decodes from concurrent decodes
that only merge on completion. See docs/phase-9f.md for the measurements.
