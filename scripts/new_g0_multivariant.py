"""Create a two-resolution HLS fixture from the existing local G0 source."""
import argparse
from pathlib import Path
import subprocess
import sys

VARIANTS = (("low", 320, 180, 500_000), ("high", 640, 360, 1_500_000))


def master_playlist():
    lines = ["#EXTM3U", "#EXT-X-VERSION:7"]
    for name, width, height, bandwidth in VARIANTS:
        lines.extend([f"#EXT-X-STREAM-INF:BANDWIDTH={bandwidth},RESOLUTION={width}x{height}", f"{name}/index.m3u8"])
    return "\n".join(lines) + "\n"


def create(source: Path, destination: Path):
    if not source.is_file():
        raise ValueError("calibration source does not exist")
    destination.mkdir(parents=False, exist_ok=False)
    root = destination.resolve()
    for name, width, height, _ in VARIANTS:
        folder = root / name
        folder.mkdir()
        subprocess.run([
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-n", "-i", str(source),
            "-map", "0:v:0", "-map", "0:a:0", "-vf", f"scale={width}:{height}",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "medium", "-crf", "18",
            "-g", "120", "-keyint_min", "120", "-sc_threshold", "0",
            "-c:a", "aac", "-b:a", "192k", "-hls_time", "2", "-hls_playlist_type", "vod",
            "-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", "init.mp4",
            "-hls_segment_filename", (folder / "segment%03d.m4s").as_posix(),
            "-f", "hls", (folder / "index.m3u8").as_posix(),
        ], check=True)
    (root / "index.m3u8").write_text(master_playlist(), encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        create(args.source, args.destination)
        print("Created local two-resolution HLS fixture.")
        return 0
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Fixture creation failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
