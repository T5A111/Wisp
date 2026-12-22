# Wisp media replay

Production sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/script)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies and pins
sibling Servo crates to the same commit.

In htmlmediaelement.rs, reaching the end of a video sets
the ready state to HAVE_CURRENT_DATA, and nothing raised it afterwards. A replay
returned to the start and then waited forever. Finishing a seek now restores the
ready state. The related change in ../servo-media-gstreamer keeps the position
at the end, so that `ended` stays true until the page moves.

An HLS or DASH address in a media element now fails at once with the standard
"not supported" error. It used to wait forever and kept the document loading.
canPlayType no longer claims HLS, see ../servo-media-gstreamer.

script_mutation_observers.rs and mutationobserver.rs avoid quadratic work for pages
that add many nodes at once. An observer joins the pending list once instead of once
per record, and the temporary roots are released in the order that is cheap.

userscripts.rs runs user scripts only in documents that belong to a window. Documents
made by DOMParser ran every script again in the window of the page that made them.

Remove this override when upstream has these three fixes and can replay a video that has ended, and reject or play streaming playlists.

## CORS of preloaded files and the select arrow

- document_metadata/processingoptions.rs: an empty or invalid `crossorigin` means anonymous, also
  for `modulepreload`, `preload` and `prefetch`. Before, such a file was fetched without an
  `Origin` header, the cached response had no CORS headers, and every style and script of sites
  that keep their files on another host was then refused.
- form_controls/htmlselectelement.rs: the arrow inherits `appearance` and has the id
  `wisp-select-arrow`, which the style adjuster looks for.
- The select also holds a spacer with the same id for the room that Chromium leaves around its text.
- input_type: the default labels of file, submit and reset buttons are in Traditional Chinese.

## Streaming

- dom/media/mediasource.rs, sourcebuffer.rs, sourcebufferlist.rs: Media Source Extensions. Parsing and
  storage are in [servo-media-player](../servo-media-player/WISP.md).
- embedded_content/mediasourceplayback.rs: the element decides by itself what is buffered and ready. The
  player is created when there is something to play at the wanted position, and a seek waits for its data.
- dom/window/window.rs and dom/url/url.rs keep the addresses of media sources apart from those of blobs.
- mediacapabilities.rs, videoplaybackquality.rs: what players ask before they choose a quality. Late
  pictures are not known, so `droppedVideoFrames` is always 0.
- htmlmediaelement.rs: `waiting` was fired in the wrong case, and a second update of the state paused a
  video that was playing.
- dom/svg/svgsvgelement.rs: a copy made by `cloneNode` had lost its `viewBox` ratio and was cut off.

## Playback and icons

- dom/svg/svgsvgelement.rs, window/window.rs: the serialized copy of an SVG holds the computed colors and is
  made again when they change. `wisp-svg-style` tells src/engine/svg_color.js.
- event_loop/script_thread.rs: an earlier rendering update replaces a later one that is already scheduled, and
  a page that waits for the renderer goes on after 17 ms without it.
- media_elements/media_frame_renderer.rs: a hidden page keeps the last picture and sends it on return.

## Sound of a page

- htmlmediaelement.rs, dom/audio/audiocontext.rs: every player is a `Source` of
  servo-media-player/sound.rs, which reports pages with sound and silences them for the embedder.
  The `muted` attribute goes through it too, so that a page cannot undo the choice of the user.
