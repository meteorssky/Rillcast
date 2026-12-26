import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


@unittest.skipUnless(sys.platform == "win32" and shutil.which("ffmpeg") and shutil.which("ffprobe"),
                     "Windows, ffmpeg and ffprobe required")
class ContinuousHlsTests(unittest.TestCase):
    def test_requested_and_default_frame_rates(self):
        script = Path(__file__).with_name("new-g0-continuous-hls.ps1")
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source.mkv"
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=160x90:r=60",
                            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "1",
                            "-c:v", "ffv1", "-c:a", "pcm_s16le", str(source)],
                           capture_output=True, check=True, timeout=30)
            for rate in (30, 60):
                output = root / f"rate{rate}"
                command = ["powershell", "-NoProfile", "-File", str(script), "-SourcePath", str(source),
                           "-OutputDirectory", str(output)]
                if rate == 30:
                    command += ["-FrameRate", "30"]
                subprocess.run(command, capture_output=True, check=True, timeout=30)
                result = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0",
                                         "-show_entries", "stream=r_frame_rate", "-of", "json",
                                         str(output / "index.m3u8")], capture_output=True, text=True,
                                        check=True, timeout=15)
                self.assertEqual(json.loads(result.stdout)["streams"][0]["r_frame_rate"], f"{rate}/1")
            invalid = root / "invalid"
            result = subprocess.run(["powershell", "-NoProfile", "-File", str(script), "-SourcePath", str(source),
                                     "-OutputDirectory", str(invalid), "-FrameRate", "24"],
                                    capture_output=True, timeout=15, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(invalid.exists())


if __name__ == "__main__":
    unittest.main()
