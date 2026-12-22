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

This implementation targets small icons. The reference box bounds the image
and hit testing. Out-of-box overflow is clipped. Polygons above 512 points or
1024 CSS pixels per side retain upstream behavior. Rasterization is capped at
2048 pixels per axis. Continuously changing shapes can produce new cache keys.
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
