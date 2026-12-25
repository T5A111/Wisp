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

## Typing in editing hosts

Servo has the commands of `execCommand` behind `dom_exec_command_enabled`, which Wisp turns on. What the
user does in a `contenteditable` element is in dom/document/host_editing.rs:

- `beforeinput` and `input` carry the text, the files of a paste and the target ranges (inputevent.rs). An
  editor that cancels the event has handled the key, so that Space does not scroll the page.
- The caret moves by character, word, line, page and document, also over empty lines and elements that
  cannot be edited. Lines are found by asking layout for the boxes of the text and for the text at a point.
- Input methods. The text being composed is found again before the caret after each change, because editors
  build their nodes anew.
- Cut, paste of plain text and select all stay inside the editing host.
- execcommand/contenteditable/range.rs restored a font size of 7 after a selection was replaced.
- layout_dom/servo_layout_node.rs names the empty line with the caret, which servo-layout paints.

- `Selection.modify`, which Lexical and others use to delete and to move the caret.
- `dom_composition_event_enabled` is on. React only passes composition events on if `CompositionEvent`
  exists, so its editors lost everything written with an input method.
- A focus change decides again whether the caret is shown. It is set before the element gets the focus.
- Where a line breaks inside of a text, the selection knows on which of the two lines the caret is.

Not there: undo for a plain `contenteditable` (editors have their own), and HTML when a page or a plain
`contenteditable` is copied or pasted. What an editor writes to the clipboard as HTML or in a form of its
own stays available to pages in the same Wisp window, while the system gets the plain text.

## Boxes and text of a selection

- dom/range/range.rs: the rectangles of a range contain its text, also of a part of a text node, and only
  the elements that are selected. Text had none before. `WANTED_CHARACTERS` tells layout which part.
- dom/selection.rs: the text of a selection has a line for each block, a blank line between paragraphs and
  tabs between table cells. It was one long line.

## Styles in a shadow root

css/stylesheetlist.rs, html/document_metadata/htmlstyleelement.rs and htmllinkelement.rs: a style element or
link that a script adds to a shadow root, removes from it or changes there marks the shadow root as changed.
Before, its elements kept the old styles until something else restyled them.

## Blob URLs end with their page

dom/globalscope/globalscope.rs, dom/url/url.rs: a page or worker revokes its blob URLs when it is torn down.
Before, the file manager kept their bytes for as long as the browser ran. A second URL for the same blob has
a copy of its own, which now goes away when that URL is revoked.

## Pages that crash

event_loop/script_thread.rs: a script thread that ends with a panic tells the constellation, which shows
the crash page. Before, the page stayed on the screen until something was sent to it. In
dom/document/document.rs a title starts a panic if `WISP_TEST_PANIC` is set, for the test of this.
vendor/servo-script-bindings/settings_stack.rs lets a panic from below the script engine go on when the
outermost script ends, also if that script failed. A second one ended the whole program.
vendor/servo-constellation gives the crash page a new event loop and no sandbox.

## Pages that never stop

event_loop/script_thread.rs: messages of the constellation wait behind a running script, so a page with an
endless loop kept its thread and memory for good after its tab was closed. `interrupt_script` lets the
running script look for such a message. The script ends if its page is closed, or if the user loads another
page in its place or reloads it after more than three seconds. Messages read early are handled first and in order.

## Inline SVG

- dom/svg/svgresource.rs: files that `<use href="file.svg#name">` refers to, from the same origin only. Each document
  requests a file once and keeps it as a document without scripts. `xlink:href` works as well, and the copied
  elements are in a `<defs>`, so that only the `<use>` draws them. A gradient that a copied element refers to is not
  copied.
- dom/svg/svgsvgelement.rs `copy_paint_of_children`: the direct children get their computed colors in the
  serialized copy, also in closed shadow trees.
- dom/svg/svggeometryelement.rs: `getTotalLength` and `getPointAtLength`, from the attributes.

document.rs: `document.open()` no longer restarts the clock of the window. Every later use of an animation that
had ended, e.g. a restyle, showed its first frame again.

css/cssscoperule.rs: the CSSOM interface of `@scope`. Without it a script that lists the rules of a sheet ends the
page with a panic.

## Offline use

- dom/indexeddb: indexes, key ranges, cursors, `getAll`, blobs, transactions in the order that they were made in, versions
  and `blocked` changes. A connection without open transactions costs nothing.
- dom/serviceworker: rewritten together with ../servo-net/service_workers.rs, which keeps the registrations and
  decides which requests a worker answers. `serviceworker_manager.rs` runs the workers of an origin and ends each after
  30 seconds without work. `fetchevent.rs`, `clients.rs` and `cache.rs`/`cachestorage.rs` are new or complete.
  Not there: push, background sync, module workers, `openWindow`, `focus`, `navigate`, navigation preload,
  `updateViaCache`, and requests with a body. `clients` lists only pages that used `navigator.serviceWorker`.
- dom/workers: a worker that is ended while it waits wakes up and ends. Before, its thread and memory stayed until its
  page was closed.

## Copied text

clipboard_forms.rs and dom/document/copied_html.rs: copied parts of pages keep their format, also in other programs and
in pages with a process of their own.

dom/range/range.rs: `getClientRects` skips text whose parent is no element instead of ending the page with a panic.

## Permission for notifications

- dom/serviceworker/notification.rs: `Notification.requestPermission()` no longer stops the page while the user decides.
- dom/userscripts.rs: Wisp passes the origins that may show notifications as an entry named `wisp-notifications`, so that
  their pages find the permission from the start.
