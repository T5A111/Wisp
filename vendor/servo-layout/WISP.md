# Wisp polygon clips

Production sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/layout)
under [MPL 2.0](LICENSE). The standalone manifest expands workspace dependencies
and retains the Servo and Stylo pins. Upstream test modules remain upstream.

In display_list/clip.rs, resolve polygon offsets against the selected CSS box.
In display_list/mod.rs, represent the polygon as a white alpha image in
WebRender's clip chain. Only finite numeric coordinates and fixed XML tokens
enter the internal image request. Existing Servo image caching and pending
rasterization notifications handle reuse and invalidation. A pending or failed
mask clips everything. The DOM hit test uses winding or parity in hit_test.rs.

`path()` takes the same way after kurbo has turned its curves into lines;
`shape()` keeps upstream behavior. The bounds of the outlines, up to 1024 CSS
pixels outside of the reference box, limit the image and hit testing. Outlines
above 8192 points in total keep upstream behavior. A mask has at most two
million pixels and is stretched. Upright rectangles need no mask. While the
mask of a small shape is pending nothing is shown, that of a large one shows
its bounds. Continuously changing shapes can produce new cache keys.
Remove this override when upstream supports equivalent polygon clips and
passes tests/phase45b.html with both fill rules.

Phase 4.5C changes display_list/background.rs to size both tile axes before
resolving background-position. When only one axis uses round and the other
is auto, restore the image's natural aspect ratio if available. Keep this
change until upstream passes tests/phase45c.html (WISP_TEST_SPRITE45).

Phase 4.5D shares image_raster_size in context.rs between replaced.rs and
display_list/mod.rs. Round SVG texture dimensions after applying device scale
without changing layout coordinates. Raster images still use their existing
image keys. Verify upstream with tests/phase45d.html (WISP_TEST_DPI45) before
removing this change.

Phase 8E-3 in display_list/stacking_context.rs insets scrollport radii by
the adjacent border widths to match the padding box. Check hidden and auto
containers in tests/phase8e1.html with WISP_TEST_CORNERS before removing it.

display_list/mod.rs also paints a single url() mask over a solid background
color. It shares the tile layout of background images, so any box shape, size,
position, repeat, origin and clip works. The mask image is drawn directly and
tinted by a color matrix. A loading or failed mask paints nothing, as the
specification requires. Servo loads mask images without CORS, so an image that
other browsers would refuse is shown here. No script can read those pixels.
Vector masks are rasterized at no more than 2048 pixels per axis. Luminance
masks, several layers, fragment references and masks over a background image
keep upstream behavior, and descendants are never masked.

## Text and form controls (page display work)

- flow/inline/mod.rs `possibly_add_ellipsis`: `text-overflow` and `-webkit-line-clamp`. A line is
  shortened before it is aligned; floats and absolutes stay. The line box keeps the former width as
  scrollable overflow, because pages compare `scrollWidth` with `clientWidth`. After the last
  allowed line the container ends, and the remaining lines are overflow. Only horizontal
  left-to-right lines are shortened, and the limit counts lines directly in the container, not
  those of nested blocks.
- display_list/text_background.rs: `background-clip: text`. WebRender cannot clip to text, so the
  glyphs are drawn in cells of a few pixels with the color of the gradient there. A picture as
  background is replaced by black, and text in a nested stacking context is not covered.
- `build_form_control` paints checkboxes and radio buttons from `appearance`, which also carries
  their state. stylesheets/servo.css no longer builds them from pseudo-elements, so
  `appearance: none` leaves an empty box for the page to style.
- `build_plain_control` paints text fields and buttons that keep the border of the user agent sheet
  with the thin rounded line of Chromium. A page that changes the border gets exactly what it asks.
- stylesheets/servo.css: form controls have the size, font size and colors of Chromium on Windows.
  flow/mod.rs derives the width of text fields from the font, as Chromium does.
- fragment_tree/box_fragment.rs: a text field aligns by its text instead of its lower edge.
- Lists (`select multiple`) and date fields still have no interface of their own, and a legend
  stands below the border of its fieldset.
- traversal.rs names an inline SVG to script when the style of its root or of a child changed, so that its
  serialized copy gets the new colors.
- display_list/mod.rs `build_empty_line_caret`: the caret of an editing host on a line without text.
  A caret where a line breaks inside of a text was painted on both lines.
- query.rs `text_areas`: the boxes of a text node, or of some of its characters.

## Reused layouts and images without a size

- sizing.rs `UsedLazySize`: a cached layout remembers what it got from its `LazySize`. Upstream compared only
  the containing block, so the contents of a stretched item with an indefinite height kept the positions
  they had at their intrinsic height (nested column containers with `min-height`).
- replaced.rs `from_css_image`: an SVG file with a `viewBox` and no size has only a ratio, so as a background or
  mask it fills its area. An `<img>` still uses the numbers of the `viewBox`.

display_list/mod.rs and text_background.rs: colors go through `pixels::dark` if the page is to be drawn dark.
