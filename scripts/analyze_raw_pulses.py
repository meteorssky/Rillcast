"""Detect calibration flashes and 1 kHz tones in separate G0 raw captures.

The result is provisional: overlap alone does not establish a shared clock.
"""
import argparse
import json
import math
from pathlib import Path
import struct
import sys

from audit_capture_timestamps import audit, integer, load_rows, SAMPLE_RATE, TICKS_PER_SECOND

WINDOW = 240  # 5 ms at 48 kHz, exactly five cycles of 1 kHz
COS = [math.cos(2 * math.pi * i / 48) for i in range(WINDOW)]
SIN = [math.sin(2 * math.pi * i / 48) for i in range(WINDOW)]


def find_flashes(stream, rows, threshold):
    width, height = integer(rows[0], "width"), integer(rows[0], "height")
    size = width * height * 4
    result = []
    previous_bright = None
    previous_timestamp = None
    for row in rows:
        pixels = stream.read(size)
        if len(pixels) != size:
            raise ValueError("truncated video frame")
        brightness = sum(pixels[i] + pixels[i + 1] + pixels[i + 2] for i in range(0, size, 4)) / (3 * width * height)
        bright = brightness >= threshold
        timestamp = integer(row, "timestamp_100ns")
        if previous_bright is None and bright:
            raise ValueError("capture begins during a flash")
        if bright and not previous_bright:
            result.append((timestamp, (timestamp - previous_timestamp) / 10000))
        previous_bright, previous_timestamp = bright, timestamp
    if previous_bright:
        raise ValueError("capture ends during a flash")
    return result


def find_tones(stream, rows, threshold):
    block = []
    block_start = None
    candidates = []
    for row in rows:
        frames = integer(row, "frames")
        timestamp = integer(row, "timestamp_100ns")
        raw = stream.read(frames * 8)
        if len(raw) != frames * 8:
            raise ValueError("truncated audio packet")
        for index, (left, right) in enumerate(struct.iter_unpack("<ff", raw)):
            if not math.isfinite(left) or not math.isfinite(right):
                raise ValueError("non-finite audio sample")
            if not block:
                block_start = timestamp + round(index * TICKS_PER_SECOND / SAMPLE_RATE)
            block.append((left, right))
            if len(block) == WINDOW:
                amplitudes = []
                for channel in (0, 1):
                    real = sum(sample[channel] * COS[i] for i, sample in enumerate(block))
                    imag = sum(sample[channel] * SIN[i] for i, sample in enumerate(block))
                    amplitudes.append(2 * math.hypot(real, imag) / WINDOW)
                candidates.append((block_start, max(amplitudes) >= threshold))
                block.clear()
    # Merge short gaps; keep only signals lasting at least 20 ms. A final
    # active tone is rejected because its duration cannot be confirmed.
    tones = []
    start = last = None
    for timestamp, active in candidates:
        if active:
            if start is None:
                start = timestamp
            elif timestamp - last > 200_000:  # 20 ms
                if last - start + 50_000 >= 200_000:
                    tones.append(start)
                start = timestamp
            last = timestamp
    if start is not None:
        if not candidates or candidates[-1][1]:
            raise ValueError("capture ends during a tone")
        if last - start + 50_000 >= 200_000:
            tones.append(start)
    return tones


def pair(flashes, tones):
    if len(flashes) != 5 or len(tones) != 5:
        raise ValueError(f"expected five flashes and tones, found {len(flashes)} and {len(tones)}")
    for times in ([item[0] for item in flashes], tones):
        if any(abs((b - a) / TICKS_PER_SECOND - 2) > 0.25 for a, b in zip(times, times[1:])):
            raise ValueError("pulse spacing differs from calibration source")
    results = []
    for (flash, preceding_gap), tone in zip(flashes, tones):
        offset = (tone - flash) / 10000
        if abs(offset) > 500:
            raise ValueError("paired events differ by more than 500 ms")
        results.append({"flash_100ns": flash, "tone_100ns": tone,
                        "audio_minus_video_ms": offset, "preceding_frame_gap_ms": preceding_gap,
                        "video_sampling_interval_ms": [offset, offset + preceding_gap]})
    return results


def check_audio_quality(summary, audio_rows, allow_initial):
    flags = summary["audio_flagged_packets"]
    if flags["timestamp_error"]:
        raise ValueError("audio contains timestamp-error flags; inspect and recapture")
    discontinuities = flags["discontinuity"]
    if discontinuities and (not allow_initial or discontinuities != [0]):
        raise ValueError("audio contains discontinuity flags; inspect and recapture")
    residual = summary["max_audio_packet_timing_residual_ms"]
    if residual is None or residual > 20:
        raise ValueError("audio packet timing is insufficient or has a gap over 20 ms")
    if not discontinuities:
        return None
    first = audio_rows[0]
    # Only a first-packet flag can be considered, and only when the first
    # detected signal follows that entire packet by at least 250 ms.
    return (integer(first, "timestamp_100ns")
            + round(integer(first, "frames") * TICKS_PER_SECOND / SAMPLE_RATE)
            + 2_500_000)

def check_initial_guard(guarded_until, flashes, tones):
    if guarded_until is not None and min(tones[0], flashes[0][0]) < guarded_until:
        raise ValueError("initial discontinuity is too close to the first event")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path)
    parser.add_argument("audio", type=Path)
    parser.add_argument("--brightness", type=float, default=200, help="mean RGB threshold from 0 to 255")
    parser.add_argument("--tone-amplitude", type=float, default=0.02, help="1 kHz amplitude threshold from 0 to 1")
    parser.add_argument("--allow-initial-discontinuity", action="store_true", help="permit only a first-packet discontinuity before a 250 ms guard interval")
    args = parser.parse_args()
    if not 0 < args.brightness < 255 or not 0 < args.tone_amplitude < 1:
        parser.error("invalid detection threshold")
    try:
        video_rows = load_rows(args.video.with_suffix(".frames.csv"))
        audio_rows = load_rows(args.audio.with_suffix(".packets.csv"))
        summary = audit(video_rows, args.video.stat().st_size, audio_rows, args.audio.stat().st_size)
        guarded_until = check_audio_quality(summary, audio_rows, args.allow_initial_discontinuity)
        with args.video.open("rb") as video, args.audio.open("rb") as audio:
            flashes = find_flashes(video, video_rows, args.brightness)
            tones = find_tones(audio, audio_rows, args.tone_amplitude)
        results = pair(flashes, tones)
        check_initial_guard(guarded_until, flashes, tones)
        print(json.dumps({"events": results, "clock_alignment_verified": False,
                          "initial_discontinuity_accepted": guarded_until is not None,
                          "note": "Provisional timestamps. Video sampling interval assumes one transition between the previous dark frame and the detected bright frame, with tone time fixed; it excludes clock, audio detection and device delays."}, indent=2))
        return 0
    except (OSError, ValueError, KeyError) as error:
        print(f"Pulse analysis failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())




