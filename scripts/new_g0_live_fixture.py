"""Publish a bounded, synthetic sliding HLS playlist for local G0 experiments."""
import argparse
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import shutil
import sys
import time

WINDOW = 5
PERIOD = 2


def snapshot(first, unique_segments=False, continuous=False):
    if not isinstance(first, int) or first < 0:
        raise ValueError("first sequence must be nonnegative")
    origin = datetime(2026, 1, 1, tzinfo=timezone.utc)
    lines = ["#EXTM3U", "#EXT-X-VERSION:7", "#EXT-X-TARGETDURATION:2",
             f"#EXT-X-MEDIA-SEQUENCE:{first}",
             f"#EXT-X-DISCONTINUITY-SEQUENCE:{max(0, first - 1)}",
             '#EXT-X-MAP:URI="init.mp4"']
    for sequence in range(first, first + WINDOW):
        if sequence:
            lines.append("#EXT-X-DISCONTINUITY")
        at = (origin + timedelta(seconds=sequence * PERIOD)).isoformat(timespec="milliseconds").replace("+00:00", "Z")
        segment = (f"segment{sequence:03d}.m4s" if continuous else
                   f"segment000.m4s?sequence={sequence}" if unique_segments else "segment000.m4s")
        lines.extend([f"#EXT-X-PROGRAM-DATE-TIME:{at}",
                      f'#EXT-X-DATERANGE:ID="g0-live-{sequence:04}",CLASS="g0-synthetic",START-DATE="{at}",DURATION=2.0',
                      "#EXTINF:2.000000,", segment])
    return "\n".join(lines) + "\n"


def publish(directory, sequence, unique_segments=False, continuous=False):
    temporary = directory / "index.next"
    with temporary.open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(snapshot(sequence, unique_segments, continuous))
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(temporary, directory / "index.m3u8")


def create(source, destination, unique_segments=False, continuous_count=None):
    lines = (source / "index.m3u8").read_text(encoding="utf-8-sig").splitlines()
    if '#EXT-X-MAP:URI="init.mp4"' not in lines or not any(
        line == "#EXTINF:2.000000," and i + 1 < len(lines) and lines[i + 1] == "segment000.m4s"
        for i, line in enumerate(lines)
    ):
        raise ValueError("source must be the generated two-second fMP4 calibration playlist")
    for name in ("init.mp4", "segment000.m4s"):
        path = source / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError("source is missing a calibration asset")
    names = ["init.mp4", "segment000.m4s"]
    if continuous_count is not None:
        names = ["init.mp4"] + [f"segment{i:03d}.m4s" for i in range(continuous_count)]
        expected = [("#EXTINF:2.000000,", name) for name in names[1:]]
        pairs = list(zip(lines, lines[1:]))
        if any(pair not in pairs for pair in expected):
            raise ValueError("continuous source lacks required two-second segments")
        if any(not (source / name).is_file() or (source / name).stat().st_size == 0 for name in names):
            raise ValueError("continuous source has missing or empty assets")
    destination.mkdir(parents=False, exist_ok=False)
    for name in names:
        shutil.copyfile(source / name, destination / name)
    publish(destination, 0, unique_segments, continuous_count is not None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--updates", type=int, default=10)
    parser.add_argument("--unique-segments", action="store_true", help="use a different local query string for each segment")
    parser.add_argument("--continuous", action="store_true", help="use consecutive source segments instead of repeating segment 0")
    args = parser.parse_args()
    if not 1 <= args.updates <= 100:
        parser.error("updates must be between 1 and 100")
    try:
        if args.continuous and args.unique_segments:
            parser.error("--continuous and --unique-segments cannot be combined")
        create(args.source, args.destination, args.unique_segments,
               args.updates + WINDOW if args.continuous else None)
        print("Synthetic live playlist ready; updates every two seconds.", flush=True)
        for sequence in range(1, args.updates + 1):
            time.sleep(PERIOD)
            publish(args.destination, sequence, args.unique_segments, args.continuous)
        print("Playlist updates ended; the last snapshot remains live, not ENDLIST.")
        return 0
    except (OSError, ValueError) as error:
        print(f"Live fixture failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
