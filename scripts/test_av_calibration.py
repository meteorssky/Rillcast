import unittest
from check_av_calibration import check_pulses


class PulseTests(unittest.TestCase):
    def test_accepts_matching_pulses(self):
        video = " ".join(f"pts_time:{t}" for t in (2, 4, 6, 8, 10))
        audio = " ".join(f"silence_end: {t}" for t in (2.000021, 4.000021, 6.000021, 8.000021, 10.000021, 12))
        self.assertEqual(len(check_pulses(video, audio)), 5)

    def test_rejects_missing_and_shifted_pulses(self):
        with self.assertRaises(ValueError):
            check_pulses("pts_time:2", "silence_end: 2")
        video = " ".join(f"pts_time:{t}" for t in (2, 4, 6, 8, 10))
        audio = " ".join(f"silence_end: {t}" for t in (2.02, 4, 6, 8, 10, 12))
        with self.assertRaises(ValueError):
            check_pulses(video, audio)


if __name__ == "__main__":
    unittest.main()
