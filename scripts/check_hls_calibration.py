"""Inspect the timestamps of a generated HLS calibration source."""
import argparse
import json
import sys
import subprocess
from check_av_calibration import flash_starts, run
import re


def check_hls_pulses(video_log: str, audio_log: str, flash_frames: int = 1, fps: int = 60):
    video = flash_starts(video_log, flash_frames, fps)
    audio = [float(value) for value in re.findall(r"silence_end: ([\d.]+)", audio_log)]
    if len(video) != 5 or len(audio) != 6:
        raise ValueError("expected five flashes, five tones and final silence")
    for index, (flash, tone) in enumerate(zip(video, audio[:5])):
        if abs(flash - (video[0] + 2 * index)) > 0.001:
            raise ValueError("flash spacing differs from two seconds")
        if abs(tone - flash) > 0.005:
            raise ValueError(f"tone and flash differ by more than 5 ms at pulse {index + 1}")
    return list(zip(video, audio[:5]))


def check_streams(streams, expected_codec, fps=60):
    video = [s for s in streams if s["codec_type"] == "video"]
    audio = [s for s in streams if s["codec_type"] == "audio"]
    if (len(video) != 1 or len(audio) != 1 or video[0].get("codec_name") != expected_codec
            or fps not in (30, 60) or video[0].get("r_frame_rate") != f"{fps}/1" or audio[0].get("codec_name") != "aac"
            or audio[0].get("sample_rate") != "48000"):
        raise ValueError("unexpected stream codecs or rates")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("playlist")
    parser.add_argument("--codec", choices=("h264", "hevc"), default="h264")
    parser.add_argument("--flash-frames", type=int, choices=range(1, 5), default=1)
    parser.add_argument("--fps", type=int, choices=(30, 60), default=60)
    parser.add_argument("--first-12-seconds", action="store_true", help="inspect only the initial 12 seconds of a longer source")
    args = parser.parse_args()
    try:
        probe = json.loads(run("ffprobe", "-v", "error", "-protocol_whitelist", "file,crypto,data", "-show_entries", "stream=codec_type,codec_name,start_time,r_frame_rate,sample_rate", "-of", "json", args.playlist).stdout)
        check_streams(probe["streams"], args.codec, args.fps)
        # Keep both streams in the same source time base. Independent normalization
        # hides the difference in stream start times and produces a false offset.
        base = ("ffmpeg", "-hide_banner", "-nostats", "-copyts", "-protocol_whitelist", "file,crypto,data")
        if args.first_12_seconds:
            base += ("-t", "12")
        base += ("-i", args.playlist)
        video_log = run(*base, "-vf", "signalstats,metadata=select:key=lavfi.signalstats.YAVG:value=200:function=greater,showinfo", "-an", "-f", "null", "-").stderr
        audio_log = run(*base, "-vn", "-af", "silencedetect=noise=-50dB:d=0.1", "-f", "null", "-").stderr
        for flash, tone in check_hls_pulses(video_log, audio_log, args.flash_frames, args.fps):
            print(f"flash={flash:.6f}s tone={tone:.6f}s difference={(tone - flash) * 1000:+.3f}ms")
        print("HLS source check passed; playback and capture are not measured.")
        return 0
    except (OSError, ValueError, KeyError, json.JSONDecodeError, subprocess.CalledProcessError) as error:
        print(f"HLS source check failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())



