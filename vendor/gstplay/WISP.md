# Wisp GstPlay backport

The C sources, headers and Meson file are the gst-libs/gst/play directory of
[gst-plugins-bad 1.28.10](https://gstreamer.freedesktop.org/src/gst-plugins-bad/gst-plugins-bad-1.28.10.tar.xz).
The source archive SHA-256 is
`d1f977b31a955f2e4056bf76e4140aedb6514dd4ac6cf827677053b6778b37ae`.
The original copyright notices and LGPL terms are preserved in the sources
and [COPYING](COPYING).

Wisp initially changed gst_play_dispose in gstplay.c. Servo de9da00 explicitly
calls run_dispose before dropping its last reference. The following disposal
can see a cleared API bus. The bus guard is now included upstream in the
[upstream 1.28 branch](https://github.com/GStreamer/gstreamer/blob/1.28/subprojects/gst-plugins-bad/gst-libs/gst/play/gstplay.c).
Phase 4.3B also changes gstplay.c in these areas.

- On Windows prefer d3d11av1dec when both AV1 hardware decoders have their
  stock ranks and GST_PLUGIN_FEATURE_RANK is unset. A trace showed the
  D3D12 AV1 decoder blocking at PAUSED to READY. No plugin is disabled.
- The playbin element-setup callback caps appsink queues at two buffers,
  disables last-sample retention and waiting for queued samples at EOS,
  and lowers appsrc max-bytes above 8 MiB to 8 MiB. This is a nonblocking
  source watermark, not an RSS or total buffering limit.
- Skip the final position query on a full stop of an already paused
  pipeline. Preserve transient and playing updates, state teardown,
  thread join and finalization. Log playbin stop boundaries at trace level.

On Windows with the 1.28.9 MSVC SDK and clang-cl, dot-source
`scripts/dev-env.ps1` to build the replacement shared library and put it
first on the current shell's PATH under `target/gstplay-1.28.10-sdk-1.28.9`.
See `scripts/build-gstplay.ps1` for the
rebuild command and inputs. The SDK remains unchanged. The build script
also accepts 1.28.10, with a separate output directory. All other libraries
and plugins keep their SDK version, including their security patch level.
If distributing the modified DLL, include these
sources, build instructions and license, and keep the library replaceable.
