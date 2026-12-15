# Wisp GstPlay backport

The C sources, headers and Meson file are the gst-libs/gst/play directory of
[gst-plugins-bad 1.28.9](https://gstreamer.freedesktop.org/src/gst-plugins-bad/gst-plugins-bad-1.28.9.tar.xz).
The source archive SHA-256 is
`4a4e0b7bf84f868378c48f143a7ac3a98923b488a5b74f1a35ba46bc3c43f6b1`.
The original copyright notices and LGPL terms are preserved in the sources
and [COPYING](COPYING).

Wisp changes only gst_play_dispose in gstplay.c. Servo de9da00 explicitly
calls run_dispose before dropping its last reference. The following disposal
can see a cleared API bus. Check for a live bus before flushing, as in the
[upstream 1.28 branch](https://github.com/GStreamer/gstreamer/blob/1.28/subprojects/gst-plugins-bad/gst-libs/gst/play/gstplay.c).
The script retains the existing stop, join, and finalization paths.

On Windows with the 1.28.9 MSVC SDK and clang-cl, dot-source
`scripts/dev-env.ps1` to build the replacement shared library and put it
first on the current shell's PATH. See `scripts/build-gstplay.ps1` for the
rebuild command and inputs. The SDK remains unchanged. Other SDK versions
use their own library. If distributing the modified DLL, include these
sources, build instructions and license, and keep the library replaceable.
