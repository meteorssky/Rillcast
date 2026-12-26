import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
import unittest

from check_av_calibration import check_pulses
from check_hls_calibration import check_hls_pulses


class FlashWidthTests(unittest.TestCase):
    def test_two_frame_pulses_require_complete_consecutive_frames(self):
        starts = (2, 4, 6, 8, 10)
        video = " ".join(f"pts_time:{t + frame / 60:.6f}" for t in starts for frame in (0, 1))
        audio = " ".join(f"silence_end: {t}" for t in (*starts, 12))
        self.assertEqual(len(check_pulses(video, audio, 2)), 5)
        self.assertEqual(len(check_hls_pulses(video, audio, 2)), 5)
        with self.assertRaises(ValueError):
            check_pulses(video, audio)
        with self.assertRaises(ValueError):
            check_pulses(video.replace("pts_time:2.016667", "pts_time:2.050000"), audio, 2)


@unittest.skipUnless(sys.platform == "win32" and shutil.which("ffmpeg") and shutil.which("ffprobe"),
                     "Windows, ffmpeg and ffprobe required")
class HeartbeatFixtureTests(unittest.TestCase):
    def test_heartbeat_changes_background_and_preserves_pulses(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "heartbeat.mkv"
            script = Path(__file__).with_name("new-av-calibration.ps1")
            subprocess.run(["powershell", "-NoProfile", "-File", str(script), "-OutputPath", str(output), "-Heartbeat"],
                           capture_output=True, check=True, timeout=30)
            subprocess.run([sys.executable, str(Path(__file__).with_name("check_av_calibration.py")), str(output)],
                           capture_output=True, check=True, timeout=30)
            result = subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-i", str(output),
                                     "-vf", "signalstats,metadata=print:key=lavfi.signalstats.YAVG",
                                     "-an", "-frames:v", "8", "-f", "null", "-"],
                                    capture_output=True, text=True, check=True, timeout=15)
            values = [float(x) for x in re.findall(r"lavfi.signalstats.YAVG=([0-9.]+)", result.stderr)][:8]
            self.assertEqual(len(values), 8)
            self.assertTrue(all(abs(b - a) >= 5 for a, b in zip(values, values[1:])))
            self.assertEqual(values[0], values[5])

    def test_two_frame_flash_survives_30fps_conversion(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "two-frames.mkv"
            script = Path(__file__).with_name("new-av-calibration.ps1")
            subprocess.run(["powershell", "-NoProfile", "-File", str(script), "-OutputPath", str(output),
                            "-Heartbeat", "-FlashFrames", "2"], capture_output=True, check=True, timeout=30)
            subprocess.run([sys.executable, str(Path(__file__).with_name("check_av_calibration.py")),
                            str(output), "--flash-frames", "2"], capture_output=True, check=True, timeout=30)
            result = subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-i", str(output),
                                     "-vf", "fps=30,signalstats,metadata=select:key=lavfi.signalstats.YAVG:value=200:function=greater,showinfo",
                                     "-an", "-f", "null", "-"], capture_output=True, text=True, check=True, timeout=30)
            flashes = [float(x) for x in re.findall(r"pts_time:([\d.]+)", result.stderr)]
            self.assertEqual(len(flashes), 5)
            for actual, expected in zip(flashes, (2, 4, 6, 8, 10)):
                self.assertAlmostEqual(actual, expected, delta=0.04)


if __name__ == "__main__":
    unittest.main()
