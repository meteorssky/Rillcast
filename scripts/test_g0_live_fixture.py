from pathlib import Path
import tempfile
import unittest

from audit_g0_boundaries import summarize
from new_g0_live_fixture import create, publish, snapshot


class LiveFixtureTests(unittest.TestCase):
    def test_sliding_sequence_and_discontinuity_sequence(self):
        first = snapshot(0)
        later = snapshot(3)
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:0\n", first)
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:3\n", later)
        self.assertIn("#EXT-X-DISCONTINUITY-SEQUENCE:2\n", later)
        self.assertNotIn("#EXT-X-ENDLIST", later)
        self.assertEqual(summarize(later)["twitch_ad_marker_candidates"], 0)
        self.assertEqual(summarize(later)["discontinuity_tags"], 5)
        with self.assertRaises(ValueError):
            snapshot(-1)

    def test_publishes_without_overwriting_existing_directory(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, target = root / "source", root / "live"
            source.mkdir()
            (source / "index.m3u8").write_text('#EXTM3U\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:2.000000,\nsegment000.m4s\n', encoding="utf-8")
            for name in ("init.mp4", "segment000.m4s"):
                (source / name).write_bytes(b"fixture")
            create(source, target)
            publish(target, 1)
            self.assertEqual((target / "index.m3u8").read_text(), snapshot(1))
            self.assertFalse((target / "index.next").exists())
            with self.assertRaises(FileExistsError):
                create(source, target)

    def test_distinct_urls_preserve_overlapping_segment_identity(self):
        first = snapshot(0, unique_segments=True).splitlines()
        later = snapshot(1, unique_segments=True).splitlines()
        self.assertIn("segment000.m4s?sequence=0", first)
        self.assertIn("segment000.m4s?sequence=1", first)
        self.assertIn("segment000.m4s?sequence=1", later)
        self.assertNotIn("segment000.m4s?sequence=0", later)
        self.assertEqual(sum(line.startswith("segment000.m4s?") for line in later), 5)

    def test_continuous_mode_uses_distinct_existing_segments(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, target = root / "source", root / "live"
            source.mkdir()
            (source / "init.mp4").write_bytes(b"init")
            lines = ['#EXTM3U', '#EXT-X-MAP:URI="init.mp4"']
            for i in range(7):
                name = f"segment{i:03d}.m4s"
                (source / name).write_bytes(bytes([i + 1]))
                lines.extend(["#EXTINF:2.000000,", name])
            (source / "index.m3u8").write_text("\n".join(lines), encoding="utf-8")
            create(source, target, continuous_count=7)
            publish(target, 2, continuous=True)
            output = (target / "index.m3u8").read_text(encoding="utf-8")
            self.assertIn("segment002.m4s", output)
            self.assertIn("segment006.m4s", output)
            self.assertNotIn("segment001.m4s", output)
            self.assertEqual((target / "segment006.m4s").read_bytes(), b"\x07")
            (source / "segment006.m4s").unlink()
            with self.assertRaises(ValueError):
                create(source, root / "invalid", continuous_count=7)
            self.assertFalse((root / "invalid").exists())


if __name__ == "__main__":
    unittest.main()
