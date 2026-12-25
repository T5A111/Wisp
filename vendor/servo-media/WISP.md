# Wisp media entry point

Source: [Servo components/media/servo-media at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/media/servo-media), MPL-2.0.

GStreamer is loaded when something first asks for media, not when the process starts. Most pages have none. With the
list of plugins ready this takes 30 to 80 ms; Wisp makes that list in the background at its first start. The
libraries are delay-loaded (build.rs), because GIO reads the registry entries of all installed programs as soon as
it is loaded: two seconds of CPU in every process. `ServoMedia::started` is for callers that have nothing to do
without it, such as a page that goes to the background.
