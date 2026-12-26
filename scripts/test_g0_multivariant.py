from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from new_g0_multivariant import create, master_playlist


class FixtureTests(unittest.TestCase):
    def test_master_lists_two_independent_local_variants(self):
        text = master_playlist()
        self.assertEqual(text.count("#EXT-X-STREAM-INF:"), 2)
        self.assertIn("RESOLUTION=320x180\nlow/index.m3u8", text)
        self.assertIn("RESOLUTION=640x360\nhigh/index.m3u8", text)
        self.assertNotIn("://", text)

    def test_creation_preserves_existing_directory_and_passes_safe_args(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, output = root / "source.mkv", root / "result"
            source.write_bytes(b"placeholder")
            with patch("new_g0_multivariant.subprocess.run") as runner:
                create(source, output)
                self.assertEqual(runner.call_count, 2)
                self.assertIn("scale=320:180", runner.call_args_list[0].args[0])
                self.assertIn("scale=640:360", runner.call_args_list[1].args[0])
                self.assertTrue(all(call.kwargs["check"] for call in runner.call_args_list))
            self.assertEqual((output / "index.m3u8").read_text(encoding="utf-8"), master_playlist())
            with self.assertRaises(FileExistsError):
                create(source, output)
            self.assertEqual((output / "index.m3u8").read_text(encoding="utf-8"), master_playlist())
            with self.assertRaises(ValueError):
                create(root / "missing.mkv", root / "missing-output")
            self.assertFalse((root / "missing-output").exists())


if __name__ == "__main__":
    unittest.main()
