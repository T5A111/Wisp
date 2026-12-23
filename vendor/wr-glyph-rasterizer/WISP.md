# wr_glyph_rasterizer 0.70.1 for Wisp

Source is the Cargo registry release of wr_glyph_rasterizer 0.70.1 (MPL-2.0). Examples and
development dependencies are omitted. Cargo uses this copy through the root manifest's crates.io
patch.

## Color glyphs on Windows

The Windows rasterizer only knew coverage masks, so emoji were drawn as one-colored outlines.
src/platform/windows/font.rs now reads version 0 `COLR` and `CPAL` tables, draws every layer with
DirectWrite in its palette color and returns one premultiplied `ColorBitmap`. Only fonts with the
`EMBEDDED_BITMAPS` flag are examined; vendor/servo-fonts sets it for fonts with a `COLR` table and
for sizes with bitmap strikes. Glyphs without layers keep the coverage path, without GDI hinting
when the font has color tables.

Version 1 `COLR` paint graphs, `SVG ` and bitmap color tables are not supported.

src/rasterizer.rs, `request_glyphs`: a font may already be deleted while the last picture of its
page is still shown. The assertion ended the whole browser. Now the glyphs stay pending and are not
drawn.
