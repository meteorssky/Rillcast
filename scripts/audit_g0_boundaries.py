"""Summarize HLS boundary markers without exposing playlist URLs or IDs."""
import argparse
import json
from pathlib import Path
import re
import sys

MAX_BYTES = 4 * 1024 * 1024
NAME = re.compile(r"[A-Z0-9-]+")


def attributes(text):
    result = {}
    pos = 0
    while pos < len(text):
        match = NAME.match(text, pos)
        if not match or match.end() >= len(text) or text[match.end()] != "=":
            raise ValueError("invalid attribute list")
        name, pos = match.group(), match.end() + 1
        quoted = pos < len(text) and text[pos] == '"'
        if quoted:
            end = text.find('"', pos + 1)
            if end < 0:
                raise ValueError("unterminated quoted attribute")
            value, pos = text[pos + 1:end], end + 1
        else:
            end = text.find(",", pos)
            if end < 0:
                end = len(text)
            value, pos = text[pos:end], end
            if not value or '"' in value or any(c.isspace() for c in value):
                raise ValueError("invalid unquoted attribute")
        if name in result:
            raise ValueError("duplicate attribute")
        result[name] = (value, quoted)
        if pos < len(text):
            if text[pos] != "," or pos + 1 == len(text):
                raise ValueError("invalid attribute separator")
            pos += 1
    if not result:
        raise ValueError("empty attribute list")
    return result


def summarize(text):
    lines = text.splitlines()
    if not lines or lines[0].lstrip("\ufeff") != "#EXTM3U":
        raise ValueError("not an HLS playlist")
    ranges = {}
    range_tags = discontinuities = 0
    for line in lines[1:]:
        if line == "#EXT-X-DISCONTINUITY":
            discontinuities += 1
        elif line.startswith("#EXT-X-DATERANGE:"):
            values = attributes(line.partition(":")[2])
            ident = values.get("ID")
            classname = values.get("CLASS")
            if not ident or not ident[1] or not ident[0] or (classname and (not classname[1] or not classname[0])):
                raise ValueError("DATERANGE requires a quoted ID and, if present, a quoted CLASS")
            old = ranges.get(ident[0])
            new = classname[0] if classname else None
            if old is not None and new is not None and old != new:
                raise ValueError("conflicting DATERANGE CLASS for repeated ID")
            ranges[ident[0]] = old if old is not None else new
            range_tags += 1
    ads = sum(classname == "twitch-stitched-ad" or ident.startswith("stitched-ad-")
              for ident, classname in ranges.items())
    return {"discontinuity_tags": discontinuities, "daterange_tags": range_tags,
            "unique_daterange_ids": len(ranges), "twitch_ad_marker_candidates": ads}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("playlist", type=Path)
    args = parser.parse_args()
    try:
        with args.playlist.open("rb") as stream:
            content = stream.read(MAX_BYTES + 1)
        if len(content) > MAX_BYTES:
            raise ValueError("playlist exceeds 4 MiB limit")
        print(json.dumps(summarize(content.decode("utf-8-sig")), indent=2))
        return 0
    except (OSError, UnicodeError, ValueError) as error:
        print(f"Boundary audit failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
