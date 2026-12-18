"""Run from the repository root after dot-sourcing dev-env.ps1."""
import argparse
from collections import Counter
import http.server
import os
from pathlib import Path
import re
import subprocess
import tempfile
import threading

parser = argparse.ArgumentParser()
parser.add_argument("--format", choices=("webm", "mp4"), default="webm")
parser.add_argument("--destination", choices=("blank", "home"), default="blank")
parser.add_argument("--release", action="store_true")
parser.add_argument("--cycles", type=int, default=4, help="Playback tab reopen/close cycles (1-100)")
parser.add_argument("--settle", action="store_true", help="Sample again at 5, 15 and 30 seconds after closing")
parser.add_argument("--trace-pools", action="store_true", help="Log GStreamer buffer pool allocations and returns")
parser.add_argument("--runtime-test", type=Path, help="Test executable staged alongside the Windows runtime DLLs")
parser.add_argument("--video-route", choices=("shared", "upload", "switch", "recover"),
                    help="Require the experimental Painter path and verify balanced registrations")
args = parser.parse_args()
if not 1 <= args.cycles <= 100:
    parser.error("--cycles must be between 1 and 100")
if (args.settle or args.cycles != 4) and not args.runtime_test:
    parser.error("Extended tests require an existing --runtime-test binary")
players = args.cycles + 1
timeout = 100 + max(0, args.cycles - 4) * 12 + (35 if args.settle else 0)
if args.video_route and not args.runtime_test:
    parser.error("--video-route requires --runtime-test")
root = Path("target/media-test")
root.mkdir(parents=True, exist_ok=True)
clip = root / f"sample.{args.format}"
if args.format == "mp4":
    mux = ["mp4mux", "faststart=true"]
    video = ["x264enc", "tune=zerolatency", "speed-preset=ultrafast",
             "key-int-max=30", "!", "h264parse"]
    audio = ["audioconvert", "!", "voaacenc", "!", "aacparse"]
    codecs = b"H.264 + AAC"
else:
    mux = ["webmmux"]
    video = ["vp8enc", "deadline=1", "cpu-used=8", "threads=4"]
    audio = ["vorbisenc"]
    codecs = b"VP8 + Vorbis"
subprocess.run([
    "gst-launch-1.0.exe", "-q", "-e", *mux, "name=mux", "!", "filesink",
    f"location={clip.as_posix()}",
    "videotestsrc", "pattern=ball", "background-color=0xff2070c0", "num-buffers=450", "!",
    "video/x-raw,format=I420,width=1920,height=1080,framerate=30/1", "!",
    *(["videobox", "top=-72", "bottom=72", "fill=red", "!"] if args.video_route else []),
    *video, "!", "queue", "!", "mux.",
    "audiotestsrc", "wave=sine", "volume=0.02", "samplesperbuffer=1600",
    "num-buffers=450", "!", "audio/x-raw,rate=48000", "!", *audio,
    "!", "queue", "!", "mux.",
], check=True, timeout=90)


def run_staged(command, env, stderr=None):
    if not args.settle and args.cycles == 4:
        subprocess.run(command, env=env, timeout=timeout, check=True, stderr=stderr)
        return
    metrics = root / f"{args.format}-{args.video_route or 'default'}-memory.log"
    with metrics.open("wb") as output:
        result = subprocess.run(command, env=env, timeout=timeout, stdout=output, stderr=stderr)
    text = metrics.read_text(encoding="utf8", errors="replace")
    print(text)
    result.check_returncode()
    from media_pools import memory_report
    memory_report(text, args.cycles, args.settle)


class Sample(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
            return
        if self.path == "/":
            html = b"""<!doctype html><title>Video</title>
            <body style="background:#242424;color:white;font:20px sans-serif">
            <video src="/CLIP" style="width:90%" controls autoplay></video>
            <p>Wisp / 1920 x 1080 / CODECS / 30 fps</p>
            <script>
            const canvas=document.createElement('canvas');
            canvas.width=canvas.height=4;
            const gl=canvas.getContext('webgl');
            if(!gl) throw new Error(document.title='WebGL unavailable');
            gl.clearColor(0,1,0,1);
            gl.clear(gl.COLOR_BUFFER_BIT);
            const rgba=new Uint8Array(4);
            gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,rgba);
            if(rgba[1]!==255) throw new Error(document.title='WebGL readback failed');
            const v=document.querySelector('video');
            // Exercise the same timeline controls as a chapter progress bar,
            // independently of GitHub's markup and player.
            const bar=document.querySelector('p');
            const progress=bar.animate([{opacity:0.7},{opacity:1}],{duration:1000});
            progress.pause();
            progress.currentTime=500;
            if(progress.currentTime!==500) throw new Error(document.title='Timeline seek failed');
            progress.play();
            progress.cancel();
            v.onerror=()=>document.title='error '+v.error.code;
            v.ontimeupdate=()=>{if(v.currentTime>0.3)document.title='Playing '+v.videoWidth+'x'+v.videoHeight};
            v.play().catch(e=>document.title=e.name);</script>"""
            html = html.replace(b'CLIP', clip.name.encode()).replace(b'CODECS', codecs)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(html)))
            self.end_headers()
            self.wfile.write(html)
            return
        if self.path != "/" + clip.name:
            self.send_error(404)
            return
        data = clip.read_bytes()
        start, end = 0, len(data) - 1
        if self.headers.get("Range"):
            try:
                first, last = self.headers["Range"].removeprefix("bytes=").split("-")
                start = int(first)
                if last:
                    end = min(int(last), end)
                if not 0 <= start <= end:
                    raise ValueError
            except ValueError:
                self.send_error(416)
                return
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
        else:
            self.send_response(200)
        self.send_header("Content-Type", "video/" + args.format)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end-start+1))
        self.end_headers()
        self.wfile.write(data[start:end+1])


with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Sample) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    os.environ.pop("WISP_TEST_YOUTUBE", None)
    os.environ["WISP_TEST_DESTINATION"] = args.destination
    os.environ["WISP_TEST_VIDEO"] = f"http://127.0.0.1:{server.server_port}/{clip.name}"
    os.environ["WISP_MEDIA_CYCLES"] = str(args.cycles)
    os.environ.pop("WISP_MEDIA_SETTLE", None)
    if args.settle:
        os.environ["WISP_MEDIA_SETTLE"] = "1"
    # A failing GObject assertion during disposal must fail the test.
    os.environ["G_DEBUG"] = "fatal-criticals"
    trace = root / f"{args.format}-{args.destination}-play.log"
    os.environ["GST_DEBUG_FILE"] = trace.as_posix()
    os.environ["GST_DEBUG_NO_COLOR"] = "1"
    os.environ["GST_DEBUG"] = "gst-play:7,basesink:6"
    if args.trace_pools:
        os.environ["GST_DEBUG"] += ",bufferpool:7"
    try:
        profile = ["--release"] if args.release else []
        if args.runtime_test:
            exe = args.runtime_test.resolve(strict=True)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GST_", "GSTREAMER_", "GIO_"))}
            system = Path(env["SYSTEMROOT"]) / "System32"
            env.update(PATH=os.pathsep.join([str(system), str(system / "WindowsPowerShell" / "v1.0")]),
                       GST_PLUGIN_SYSTEM_PATH_1_0=str(exe.parent / "gst-plugins"),
                       GST_PLUGIN_SCANNER_1_0=str(exe.parent / "gst-plugin-scanner.exe"),
                       GST_DEBUG_FILE=str(trace.resolve()), GST_DEBUG_NO_COLOR="1",
                       GST_DEBUG=os.environ["GST_DEBUG"])
            env.pop("WISP_VIDEO49_UPLOAD", None)
            env.pop("WISP_VIDEO49_FAIL_IMPORT", None)
            env.pop("WISP_VIDEO49", None)
            if args.video_route:
                env["WISP_VIDEO49"] = "1"
                if args.video_route == "upload":
                    env["WISP_VIDEO49_UPLOAD"] = "1"
                elif args.video_route == "switch":
                    env["WISP_VIDEO49_FAIL_IMPORT"] = "1"
                elif args.video_route == "recover":
                    env["WISP_VIDEO49_FAIL_IMPORT"] = "once"
            with tempfile.TemporaryDirectory(dir=root.resolve()) as cache:
                env["GST_REGISTRY"] = str(Path(cache) / "registry.bin")
                command = [str(exe), "render_scroll_resize", "--ignored", "--nocapture"]
                if args.video_route:
                    report = root / f"{args.format}-{args.video_route}-painter.log"
                    with report.open("wb") as output:
                        run_staged(command, env, output)
                    events = report.read_text(encoding="utf8", errors="replace")
                    def counts(event):
                        return Counter(re.findall(rf"WISP49 {event} (\d+)", events))
                    live = counts("publish")
                    locks = counts("acquire")
                    if (len(live) != players or live != counts("retire") or not locks
                            or locks != counts("release") or not locks.keys() <= live.keys()
                            or "WISP49 invalid" in events):
                        raise RuntimeError(f"Unexpected Painter lifecycle in {report}: {live=} {locks=}")
                    native = events.count("native=1")
                    if args.video_route == "recover":
                        from media_pools import check_recovery
                        check_recovery(events)
                    elif args.video_route == "switch":
                        first = next(iter(live))
                        modes = re.findall(rf"WISP49 acquire {first} native=([01])", events)
                        if modes[:12] != ["1"] * 12 or "0" not in modes[12:] or native != 12:
                            raise RuntimeError(f"Missing mid-stream fallback in {report}")
                    elif native != (sum(locks.values()) if args.video_route == "shared" else 0):
                        raise RuntimeError(f"Unexpected Painter route in {report}: {native=} {locks=}")
                    print(f"Painter: {len(live)} streams retired, {sum(locks.values())} balanced locks, {native} native")
                else:
                    run_staged(command, env)
        else:
            subprocess.run(["cargo", "test", "--locked", "--bin", "wisp", *profile,
                            "render_scroll_resize", "--", "--ignored", "--nocapture"], check=True)
    finally:
        server.shutdown()

# A second dispose is valid. Only finalization must occur exactly once per player.
log = trace.read_text(encoding="utf-8", errors="replace")
started = Counter(re.findall(r"gst_play_main:<([^>]+)> Starting main thread", log))
ended = Counter(re.findall(r"gst_play_finalize:<([^>]+)> Finalizing", log))
if sum(started.values()) != players or ended != started:
    raise RuntimeError(f"Unexpected GstPlay lifetime counts: {started=} {ended=}")
print(f"{args.format}: {players} players started and finalized, trace in {trace}")
if args.trace_pools:
    from media_pools import report
    report(log)
