# Wisp font lookup patch

Production sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/fonts)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies and pins
sibling Servo crates to the same commit. Upstream tests remain upstream.

DirectWrite lists each family once, under its name in the user's language. On a
Chinese system that name is 微軟正黑體, so a lookup for Microsoft JhengHei missed
an installed font and drew boxes for fullwidth punctuation. After a miss,
system_font_service.rs asks DirectWrite which listed family the name belongs to
and remembers the answer, including failures, for at most 1024 names.

Fallback for ideographs and shared CJK punctuation follows the region in `lang`,
then the user's Windows locale. The full tag is read when a FontGroup is built,
because callers only pass its language subtag. Extension A, compatibility
ideographs and planes 2 and 3 also have fallback families now.

Remove the alias lookup when upstream resolves localized family names on Windows
(Servo issue 188).

## Text like other browsers (page display work)

- platform/windows/font_list.rs: fallback for ideographs prefers an installed Noto Sans TC, HK,
  JP, KR or SC before the Windows fonts, as Chromium does. Faces DirectWrite would simulate are
  skipped, otherwise a bold PMingLiU was found and drawn without being bold. `monospace` is
  Consolas and `system-ui` the font of the user's Windows menus.
- platform/windows/font.rs: ascent, descent and line gap are rounded to whole pixels. A font with
  hand-drawn bitmaps for the exact size (`EBLC`) uses GDI's advances and metrics and the
  `EMBEDDED_BITMAPS` flag. The flag is also set for fonts with a `COLR` table, see
  vendor/wr-glyph-rasterizer.
- glyph.rs: `start_that_fits` cuts text for an ellipsis.
- user_fonts.rs: the user's own fonts. They stand before generic families and before fallback, or
  before everything when chosen for all pages. Lists that name an icon font stay untouched,
  because ligature icons would turn into words.
- platform/windows/font.rs fills in `average_advance` and `max_advance`, which set the width of text
  fields.
