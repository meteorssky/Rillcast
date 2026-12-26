"""Audit independently captured G0 screen/audio metadata without reading media content."""
import argparse
import csv
import json
from pathlib import Path
import sys

TICKS_PER_SECOND = 10_000_000
SAMPLE_RATE = 48_000


def integer(row, key):
    try:
        result = int(row[key])
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError(f"invalid or missing {key}") from error
    if result < 0:
        raise ValueError(f"{key} must be non-negative")
    return result


def boolean(row, key):
    value = row.get(key)
    if value not in ("true", "false"):
        raise ValueError(f"invalid or missing {key}")
    return value == "true"


def load_rows(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        rows = list(csv.DictReader(stream))
    if not rows:
        raise ValueError(f"no records in {path.name}")
    return rows


def observation_stats(rows, source_times):
    key = "observed_qpc_100ns"
    present = [key in row for row in rows]
    if not any(present):
        return None  # Older capture format: do not infer a local observation.
    if not all(present):
        raise ValueError("QPC observation is missing from some records")
    observed = [integer(row, key) for row in rows]
    if any(a > b for a, b in zip(observed, observed[1:])):
        raise ValueError("QPC observations are not monotonic")
    ages = [(now - source) / 10_000 for now, source in zip(observed, source_times)]
    return {"min_age_ms": min(ages), "max_age_ms": max(ages),
            "source_in_future_count": sum(age < 0 for age in ages)}


def audit(video_rows, video_bytes, audio_rows, audio_bytes):
    width = integer(video_rows[0], "width")
    height = integer(video_rows[0], "height")
    if not 1 <= width <= 256 or not 1 <= height <= 256:
        raise ValueError("invalid video dimensions")
    video_times = []
    for index, row in enumerate(video_rows):
        if integer(row, "frame") != index or integer(row, "width") != width or integer(row, "height") != height:
            raise ValueError("video frame sequence or dimensions changed")
        video_times.append(integer(row, "timestamp_100ns"))
    if video_bytes != len(video_rows) * width * height * 4:
        raise ValueError("raw video size does not match frame metadata")
    if any(a >= b for a, b in zip(video_times, video_times[1:])):
        raise ValueError("video timestamps are not strictly increasing")

    packet_times, positions, counts = [], [], []
    flags = {"discontinuity": [], "silent": [], "timestamp_error": []}
    offset = 0
    for index, row in enumerate(audio_rows):
        current = integer(row, "frame_offset")
        count = integer(row, "frames")
        position = integer(row, "device_position")
        if current != offset or count == 0:
            raise ValueError("audio packet frame offsets are not contiguous")
        for key in flags:
            if boolean(row, key):
                flags[key].append(index)
        packet_times.append(integer(row, "timestamp_100ns"))
        positions.append(position)
        counts.append(count)
        offset += count
    if audio_bytes != offset * 8:
        raise ValueError("raw audio size does not match packet metadata")
    if any(a >= b for a, b in zip(packet_times, packet_times[1:])):
        raise ValueError("audio timestamps are not strictly increasing")

    # Packet timestamps belong to the first sample. A sample-derived endpoint
    # is an estimate; device drift and discontinuities can invalidate it.
    audio_end = packet_times[-1] + round(counts[-1] * TICKS_PER_SECOND / SAMPLE_RATE)
    start = max(video_times[0], packet_times[0])
    end = min(video_times[-1], audio_end)
    if end <= start:
        raise ValueError("video and audio timestamp ranges do not overlap")
    audio_residuals_ms = [
        ((packet_times[i + 1] - packet_times[i]) / TICKS_PER_SECOND
         - counts[i] / SAMPLE_RATE) * 1000
        for i in range(len(packet_times) - 1)
    ]
    frame_gaps_ms = [(b - a) / 10_000 for a, b in zip(video_times, video_times[1:])]
    position_steps = [b - a for a, b in zip(positions, positions[1:])]
    elapsed_ticks = packet_times[-1] - packet_times[0]
    position_rate = ((positions[-1] - positions[0]) * TICKS_PER_SECOND / elapsed_ticks
                     if elapsed_ticks > 0 and all(step > 0 for step in position_steps) else None)
    return {
        "video_frames": len(video_times), "video_width": width, "video_height": height,
        "audio_packets": len(packet_times), "audio_frames": offset,
        "overlap_seconds": (end - start) / TICKS_PER_SECOND,
        "video_frames_in_overlap": sum(start <= t <= end for t in video_times),
        "max_video_frame_gap_ms": max(frame_gaps_ms, default=None),
        "max_audio_packet_timing_residual_ms": max(map(abs, audio_residuals_ms), default=None),
        "audio_device_position": {
            "nonincreasing_steps": sum(step <= 0 for step in position_steps),
            "estimated_units_per_second": position_rate,
            "note": "Estimate from device position and packet timestamps; not necessarily the output sample rate.",
        },
        "audio_flagged_packets": flags,
        "video_qpc_observation": observation_stats(video_rows, video_times),
        "audio_qpc_observation": observation_stats(audio_rows, packet_times),
        "clock_alignment_verified": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path, help="raw RGBA file; metadata must be alongside as .frames.csv")
    parser.add_argument("audio", type=Path, help="raw stereo f32le file; metadata must be alongside as .packets.csv")
    args = parser.parse_args()
    try:
        report = audit(load_rows(args.video.with_suffix(".frames.csv")), args.video.stat().st_size,
                       load_rows(args.audio.with_suffix(".packets.csv")), args.audio.stat().st_size)
        print(json.dumps(report, ensure_ascii=False, indent=2))
        print("Timestamp overlap is not proof of a common clock or A/V sync accuracy.")
        return 0
    except (OSError, ValueError, csv.Error) as error:
        print(f"Capture audit failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
