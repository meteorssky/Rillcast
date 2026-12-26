import tempfile
from pathlib import Path
import unittest
from new_g0_boundary_fixture import BOUNDARIES, create, playlist


class BoundaryFixtureTests(unittest.TestCase):
    def test_structure_and_unique_date_ranges(self):
        lines = playlist().splitlines()
        self.assertEqual(lines.count("#EXT-X-DISCONTINUITY"), BOUNDARIES)
        self.assertEqual(lines.count("segment000.m4s"), BOUNDARIES + 1)
        ranges = [line for line in lines if line.startswith("#EXT-X-DATERANGE:")]
        self.assertEqual(len(ranges), BOUNDARIES)
        self.assertEqual(len(set(ranges)), BOUNDARIES)
        self.assertIn('ID="g0-001",CLASS="g0-synthetic",START-DATE="2026-01-01T00:00:02.000Z"', ranges[0])
        self.assertEqual(lines[-1], "#EXT-X-ENDLIST")

    def test_creation_and_existing_destination_protection(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, destination = root / "source", root / "result"
            source.mkdir()
            (source / "index.m3u8").write_text('#EXTM3U\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:2.000000,\nsegment000.m4s\n', encoding="utf-8")
            (source / "init.mp4").write_bytes(b"init")
            (source / "segment000.m4s").write_bytes(b"segment")
            create(source, destination)
            self.assertEqual((destination / "segment000.m4s").read_bytes(), b"segment")
            with self.assertRaises(FileExistsError):
                create(source, destination)
            self.assertEqual((destination / "segment000.m4s").read_bytes(), b"segment")
            (source / "segment000.m4s").write_bytes(b"")
            with self.assertRaises(ValueError):
                create(source, root / "invalid")
            self.assertFalse((root / "invalid").exists())

    def test_rejects_wrong_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "index.m3u8").write_text("#EXTM3U\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                create(root, root / "out")
            self.assertFalse((root / "out").exists())


if __name__ == "__main__":
    unittest.main()
