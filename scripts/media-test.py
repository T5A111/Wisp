"""Run from the repository root after dot-sourcing dev-env.ps1."""
import argparse
from collections import Counter
import http.server
import os
from pathlib import Path
import re
import subprocess
import threading

parser = argparse.ArgumentParser()
parser.add_argument("--format", choices=("webm", "mp4"), default="webm")
parser.add_argument("--destination", choices=("blank", "home"), default="blank")
args = parser.parse_args()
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
    "videotestsrc", "pattern=ball", "num-buffers=450", "!",
    "video/x-raw,format=I420,width=1920,height=1080,framerate=30/1", "!",
    *video, "!", "queue", "!", "mux.",
    "audiotestsrc", "wave=sine", "volume=0.02", "samplesperbuffer=1600",
    "num-buffers=450", "!", "audio/x-raw,rate=48000", "!", *audio,
    "!", "queue", "!", "mux.",
], check=True, timeout=90)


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
    # A failing GObject assertion during disposal must fail the test.
    os.environ["G_DEBUG"] = "fatal-criticals"
    trace = root / f"{args.format}-{args.destination}-play.log"
    os.environ["GST_DEBUG_FILE"] = trace.as_posix()
    os.environ["GST_DEBUG_NO_COLOR"] = "1"
    os.environ["GST_DEBUG"] = "gst-play:7,basesink:6"
    try:
        subprocess.run(["cargo", "test", "--locked", "render_scroll_resize", "--",
                        "--ignored", "--nocapture"], check=True)
    finally:
        server.shutdown()

# A second dispose is valid. Only finalization must occur exactly once per player.
log = trace.read_text(encoding="utf-8", errors="replace")
started = Counter(re.findall(r"gst_play_main:<([^>]+)> Starting main thread", log))
ended = Counter(re.findall(r"gst_play_finalize:<([^>]+)> Finalizing", log))
if sum(started.values()) != 5 or ended != started:
    raise RuntimeError(f"Unexpected GstPlay lifetime counts: {started=} {ended=}")
print(f"{args.format}: five players started and finalized, trace in {trace}")
