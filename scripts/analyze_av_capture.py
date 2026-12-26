"""Measure flash/tone timestamps in one synchronized capture; never decides G0 pass."""
import argparse
import json
import math
import re
import subprocess
import sys
from pathlib import Path

from check_av_calibration import run


def detect_events(video_log: str, audio_log: str, expected: int):
    frames = [float(v) for v in re.findall(r"pts_time:([\d.]+)", video_log)]
    if not frames or any(b < a for a, b in zip(frames, frames[1:])):
        raise ValueError("missing or non-monotonic bright frames")
    # A flash can occupy several captured frames. Group nearby detections, but
    # keep the first timestamp; five generated pulses are two seconds apart.
    flashes = [frames[0]]
    for previous, current in zip(frames, frames[1:]):
        if current - previous > 0.15:
            flashes.append(current)
    # Only silence_end followed by silence_start denotes a complete audible
    # interval. The final silence_end printed at EOF is not a new tone.
    transitions = [(kind, float(value)) for kind, value in re.findall(
        r"silence_(start|end):\s*([\d.]+)", audio_log
    )]
    tones = []
    for (kind, onset), (next_kind, end) in zip(transitions, transitions[1:]):
        if kind == "end" and next_kind == "start" and end > onset:
            tones.append(onset)
    if len(flashes) != expected or len(tones) != expected:
        raise ValueError(f"expected {expected} complete pulses, found {len(flashes)} flashes and {len(tones)} tones")
    # Pairing by order is only valid for the calibration sequence. Refuse
    # extra or dropped pulses rather than producing misleading offsets.
    for events in (flashes, tones):
        if any(abs((b - a) - 2.0) > 0.25 for a, b in zip(events, events[1:])):
            raise ValueError("pulse spacing is inconsistent with calibration source")
    return list(zip(flashes, tones))


def crop_arg(value: str) -> str:
    parts = value.split(":")
    if len(parts) != 4 or not all(part.isascii() and part.isdigit() for part in parts):
        raise argparse.ArgumentTypeError("crop must be width:height:x:y in non-negative integer pixels")
    if int(parts[0]) == 0 or int(parts[1]) == 0:
        raise argparse.ArgumentTypeError("crop width and height must be positive")
    return value


def finite_float(value: str) -> float:
    try:
        number = float(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected a number") from error
    if not math.isfinite(number):
        raise argparse.ArgumentTypeError("expected a finite number")
    return number


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path, help="file containing synchronized video and audio")
    parser.add_argument("--crop", required=True, type=crop_arg, help="white flash area as width:height:x:y")
    parser.add_argument("--brightness", type=finite_float, default=200, help="minimum mean luma, 0–255 (default 200)")
    parser.add_argument("--noise-db", type=finite_float, default=-50, help="silence threshold in dB (default -50)")
    args = parser.parse_args()
    if not 0 < args.brightness < 255 or not -100 <= args.noise_db < 0:
        parser.error("brightness must be between 0 and 255; noise-db must be -100 to below 0")
    try:
        probe = json.loads(run("ffprobe", "-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate,start_time", "-of", "json", str(args.capture)).stdout)
        video = [s for s in probe["streams"] if s["codec_type"] == "video"]
        audio = [s for s in probe["streams"] if s["codec_type"] == "audio"]
        if len(video) != 1 or len(audio) != 1:
            raise ValueError("capture must have exactly one video and one audio stream")
        width, height, x, y = map(int, args.crop.split(":"))
        if x + width > video[0]["width"] or y + height > video[0]["height"]:
            raise ValueError("crop exceeds video dimensions")
        # Keep the original shared timeline; independent timestamp rebasing can
        # change the apparent offset when stream start times differ.
        base = ("ffmpeg", "-hide_banner", "-nostats", "-copyts", "-i", str(args.capture))
        video_filter = f"crop={args.crop},signalstats,metadata=select:key=lavfi.signalstats.YAVG:value={args.brightness}:function=greater,showinfo"
        video_log = run(*base, "-vf", video_filter, "-an", "-f", "null", "-").stderr
        audio_log = run(*base, "-vn", "-af", f"silencedetect=noise={args.noise_db}dB:d=0.1", "-f", "null", "-").stderr
        pairs = detect_events(video_log, audio_log, 5)
        offsets = [(tone - flash) * 1000 for flash, tone in pairs]
        for index, ((flash, tone), offset) in enumerate(zip(pairs, offsets), 1):
            print(f"{index}: flash={flash:.6f}s tone={tone:.6f}s audio-minus-video={offset:+.3f}ms")
        print(f"mean={sum(offsets) / len(offsets):+.3f}ms max_abs={max(map(abs, offsets)):.3f}ms")
        print(f"video rate={video[0].get('avg_frame_rate', 'unknown')}; timestamps are detection thresholds, not calibrated physical delay")
        return 0
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, json.JSONDecodeError) as error:
        print(f"Capture analysis failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
