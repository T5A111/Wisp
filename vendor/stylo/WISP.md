# Wisp Stylo patch

The `style/` directory and upstream README come from
[servo/stylo f8f9c17](https://github.com/servo/stylo/tree/f8f9c17694db43ca9fa87c167ff2b0e482ddc846)
under MPL 2.0. The workspace manifest points sibling packages at the same
commit so Servo and this crate share a single set of types.

`style/values/specified/length.rs` accepts six container-relative units in
Servo, keeping the page rule restriction. With Servo de9da00,
`ServoDangerousStyleElement::query_container_size` is unimplemented.
`style/stylesheets/container_rule.rs` uses the latest content-box measurements
from Wisp's media_containers.js instead of calling this method. The script
uses ResizeObserver and sets --wisp-cq-width and --wisp-cq-height as unitless
CSS pixels on declared size containers. Treat both values as untrusted.
Missing axes use Stylo's small viewport fallback for length units.

Phase 4.4A enables the container shorthand and @container parsing under
the same Servo preference as the two longhands. The selector map uses
Stylo's native condition evaluation and ancestor lookup. matching.rs
requests descendant rematching when a measured container changes size,
name, axis or writing mode. The measurement may arrive after first paint.

Servo de9da00 has unimplemented branches in both CSSOM paths for
CssRule::Container. On Servo only, rule_parser.rs stores a container group
in MediaRule with an empty media list and separate ContainerConditions.
stylist.rs registers these conditions independently of media queries.
The group serializes as @container but exposes CSSMediaRule to scripts.
Revisit this adapter when Servo provides CSSContainerRule. Remove the
measurement bridge once native layout passes phase43a.html and phase44a.html.

Wisp also enables a restricted mask-image longhand. The parser in
`style/values/specified/image.rs` accepts non-repeating horizontal and
vertical linear gradients with two absolute colors at one percentage,
one opaque and the other transparent. `style/style_adjuster.rs` converts
a single layer into an inset clip when the author has no clip-path.
This cannot implement soft gradients or compositing. The vector
parser may accept lists of valid layers, but only one layer is painted.
Remove this conversion and restore upstream longhands.toml when native
mask painting passes the horizontal and vertical probes in phase42c.html.

Phase 4.5B enables the mask shorthand and positioning, sizing and repeat
longhands. A single base64 PNG data URL (up to 32768 characters, at most
512 pixels per axis) can mask an absolute solid background without a
background image. The adjuster wraps the validated payload in an alpha
SVG and reuses background tiling. This changes computed background values.
It does not mask descendants, borders or text. External sources, luminance,
non-border clipping and multilayer composition remain unsupported. Feature
queries for individual properties cannot detect these painting limitations.

## Page display work

- `text-overflow`, `background-clip: text`, `appearance`, `accent-color`, `-webkit-line-clamp`,
  `-webkit-box-orient` and `display: -webkit-box` are parsed in Servo. The unprefixed `line-clamp`
  stays off as in Chromium.
- style_adjuster.rs turns a vertical `-webkit-box` into a block container and a horizontal one into
  a flex container. `adjust_for_form_controls` adds the state to a checkbox or radio button that
  a page asked for by name, and hides the arrow in the shadow tree of a select without appearance.
- `Appearance` has three more values for those states. Only user agent sheets can name them.
- device/servo.rs: `ButtonFace` and `ButtonBorder` are the colors of Chromium.

stylesheets/rule_parser.rs: `@scope` is on, as Servo has no preference for it.
