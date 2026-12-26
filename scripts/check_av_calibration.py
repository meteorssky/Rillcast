"""Check the generated calibration source, not the playback/capture chain."""
import argparse
import json
import re
import subprocess
import sys

EXPECTED = [2.0, 4.0, 6.0, 8.0, 10.0]


def flash_starts(video_log: str, flash_frames: int, fps: int = 60) -> list[float]:
    video = [float(value) for value in re.findall(r"pts_time:([\d.]+)", video_log)]
    if fps not in (30, 60) or flash_frames not in range(1, 5) or len(video) != len(EXPECTED) * flash_frames:
        raise ValueError("unexpected number of bright frames")
    starts = video[::flash_frames]
    for start, offset in zip(starts, range(0, len(video), flash_frames)):
        if any(abs(video[offset + frame] - (start + frame / fps)) > 0.001 for frame in range(flash_frames)):
            raise ValueError(f"bright frames are not consecutive at {fps} fps")
    return starts


def check_pulses(video_log: str, audio_log: str, flash_frames: int = 1) -> list[tuple[float, float]]:
    video = flash_starts(video_log, flash_frames)
    # The last silence_end belongs to end of file, not the start of a tone.
    audio = [float(value) for value in re.findall(r"silence_end: ([\d.]+)", audio_log)]
    if len(video) != len(EXPECTED) or len(audio) != len(EXPECTED) + 1:
        raise ValueError(f"expected five flashes and five tones, found {len(video)} and {max(0, len(audio) - 1)}")
    pairs = list(zip(video, audio[:-1]))
    for expected, (flash, tone) in zip(EXPECTED, pairs):
        if abs(flash - expected) > 0.001 or abs(tone - expected) > 0.001:
            raise ValueError(f"unexpected pulse near {expected}s: flash={flash}, tone={tone}")
    return pairs


def run(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, check=True, capture_output=True, text=True, encoding="utf-8", errors="replace")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source")
    parser.add_argument("--flash-frames", type=int, choices=range(1, 5), default=1)
    args = parser.parse_args()
    try:
        probe = json.loads(run("ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name,start_time,r_frame_rate,sample_rate", "-of", "json", args.source).stdout)
        streams = probe["streams"]
        video = [s for s in streams if s["codec_type"] == "video"]
        audio = [s for s in streams if s["codec_type"] == "audio"]
        if (len(video) != 1 or len(audio) != 1 or video[0].get("codec_name") != "ffv1"
                or video[0].get("r_frame_rate") != "60/1" or audio[0].get("codec_name") != "pcm_s16le"
                or audio[0].get("sample_rate") != "48000"
                or abs(float(video[0]["start_time"])) > 0.001 or abs(float(audio[0]["start_time"])) > 0.001):
            raise ValueError("unexpected streams, rate, codec, or start time")
        video_log = run("ffmpeg", "-hide_banner", "-nostats", "-i", args.source, "-vf", "signalstats,metadata=select:key=lavfi.signalstats.YAVG:value=200:function=greater,showinfo", "-an", "-f", "null", "-").stderr
        audio_log = run("ffmpeg", "-hide_banner", "-nostats", "-i", args.source, "-vn", "-af", "silencedetect=noise=-50dB:d=0.1", "-f", "null", "-").stderr
        for flash, tone in check_pulses(video_log, audio_log, args.flash_frames):
            print(f"flash={flash:.6f}s tone={tone:.6f}s difference={(tone - flash) * 1000:+.3f}ms")
        print("Source check passed; this does not measure the playback or capture chain.")
        return 0
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, json.JSONDecodeError) as error:
        print(f"Source check failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
