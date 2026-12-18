"""Windows MSVC: run from the project root after dot-sourcing dev-env.ps1."""
import json
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    # Only the encoder needs the full SDK. The player runs with the staged plugins.
    for color in ("red", "blue"):
        subprocess.run([
            "gst-launch-1.0.exe", "-q", "videotestsrc", f"pattern={color}", "num-buffers=1",
            "!", "video/x-raw,format=I420,width=1920,height=1080,framerate=30/1",
            "!", "x264enc", "byte-stream=true", "tune=zerolatency",
            "!", "video/x-h264,stream-format=byte-stream", "!", "filesink",
            f"location=target/interop-{color}.h264",
        ], check=True, timeout=30)

    # Encode one continuous sequence with a single time base. Alternating
    # BT.709 colors catch stale textures when decoder surfaces are recycled.
    root = Path("target")
    with tempfile.TemporaryDirectory(dir=root) as scratch:
        raw = Path(scratch) / "colors.i420"
        pixels = 1920 * 1080
        with raw.open("wb") as output:
            for y, u, v in [(63, 102, 240), (32, 240, 118)] * 16:
                for value, length in ((y, pixels), (u, pixels // 4), (v, pixels // 4)):
                    output.write(bytes([value]) * length)
        subprocess.run([
            "gst-launch-1.0.exe", "-q", "filesrc", f"location={raw.as_posix()}",
            "!", "rawvideoparse", "format=i420", "width=1920", "height=1080", "framerate=30/1",
            "!", "x264enc", "byte-stream=true", "tune=zerolatency", "speed-preset=ultrafast",
            "!", "video/x-h264,stream-format=byte-stream", "!", "filesink",
            "location=target/interop-stream.h264",
        ], check=True, timeout=30)
    runtime = (root / "release").resolve()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GST_", "WISP_TEST_"))}
    env.update(
        GST_PLUGIN_SYSTEM_PATH_1_0=str(runtime / "gst-plugins"),
        GST_PLUGIN_SCANNER_1_0=str(runtime / "gst-plugin-scanner.exe"),
        WISP_TEST_GPU46="1",
    )
    build = subprocess.run([
        "cargo", "test", "--release", "--offline", "--locked", "--bin", "wisp",
        "--features", "video-interop-test", "--no-run", "--message-format=json-render-diagnostics",
    ], stdout=subprocess.PIPE, encoding="utf8", check=True)
    artifacts = (json.loads(line) for line in build.stdout.splitlines())
    exe = next(a["executable"] for a in artifacts if a.get("executable") and a["target"]["name"] == "wisp")
    env["PATH"] = str(runtime) + os.pathsep + env["PATH"]
    # The blank page can finish before Servo's asynchronous plugin scan.
    # Prime a private registry with the same staged plugins and scanner.
    with tempfile.TemporaryDirectory(dir=runtime.parent) as cache:
        env["GST_REGISTRY_1_0"] = str(Path(cache) / "registry.bin")
        subprocess.run(["gst-inspect-1.0.exe", "d3d11testsrc"], env=env,
                       stdout=subprocess.DEVNULL, check=True, timeout=30)
        test = subprocess.run([
            exe, "video_d3d11_wgl", "--ignored", "--nocapture",
        ], env=env, timeout=45, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(test.stdout.decode("utf8", errors="replace"))
    test.check_returncode()
    if test.stdout.count(b"4096/4096") != 4:
        raise RuntimeError("Expected four verified GPU textures")
    if test.stdout.count(b"Media frames=") != 4:
        raise RuntimeError("Expected four completed stream scenarios")


if __name__ == "__main__":
    main()
