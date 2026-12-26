"""Build a synthetic local HLS VOD with 51 discontinuities and date ranges."""
import argparse
from datetime import datetime, timedelta, timezone
from pathlib import Path
import shutil
import sys

BOUNDARIES = 51


def playlist(boundaries=BOUNDARIES):
    if not 1 <= boundaries <= 100:
        raise ValueError("boundary count must be between 1 and 100")
    start = datetime(2026, 1, 1, tzinfo=timezone.utc)
    lines = ["#EXTM3U", "#EXT-X-VERSION:7", "#EXT-X-TARGETDURATION:2",
             "#EXT-X-MEDIA-SEQUENCE:0", "#EXT-X-PLAYLIST-TYPE:VOD",
             '#EXT-X-MAP:URI="init.mp4"',
             "#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:00.000Z"]
    for index in range(boundaries + 1):
        if index:
            at = (start + timedelta(seconds=index * 2)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
            lines.extend(["#EXT-X-DISCONTINUITY",
                          f'#EXT-X-DATERANGE:ID="g0-{index:03d}",CLASS="g0-synthetic",START-DATE="{at}",DURATION=2.0'])
        lines.extend(["#EXTINF:2.000000,", "segment000.m4s"])
    lines.append("#EXT-X-ENDLIST")
    return "\n".join(lines) + "\n"


def create(source: Path, destination: Path):
    source_manifest = (source / "index.m3u8").read_text(encoding="utf-8-sig")
    lines = source_manifest.splitlines()
    if '#EXT-X-MAP:URI="init.mp4"' not in lines:
        raise ValueError("source must be the generated fMP4 calibration playlist")
    if not any(line.startswith("#EXTINF:2.000000,") and i + 1 < len(lines) and lines[i + 1] == "segment000.m4s" for i, line in enumerate(lines)):
        raise ValueError("source must have the expected two-second first segment")
    for name in ("init.mp4", "segment000.m4s"):
        path = source / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"missing or empty source asset: {name}")
    destination.mkdir(parents=False, exist_ok=False)
    for name in ("init.mp4", "segment000.m4s"):
        shutil.copyfile(source / name, destination / name)
    (destination / "index.m3u8").write_text(playlist(), encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="validated HLS calibration directory")
    parser.add_argument("destination", type=Path, help="new output directory")
    args = parser.parse_args()
    try:
        create(args.source, args.destination)
        print(f"Created synthetic VOD with {BOUNDARIES} discontinuities and date ranges.")
        return 0
    except (OSError, ValueError) as error:
        print(f"Fixture creation failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
