import argparse
import unittest
from analyze_av_capture import crop_arg, detect_events


def video_log(times):
    return " ".join(f"pts_time:{t}" for t in times)


def audio_log(times):
    return "silence_start: 0 " + " ".join(f"silence_end: {t} silence_start: {t + 0.05}" for t in times) + " silence_end: 12"


class CaptureTests(unittest.TestCase):
    def test_groups_frames_and_ignores_eof_silence(self):
        frames = [x for t in (2, 4, 6, 8, 10) for x in (t, t + 0.016)]
        pairs = detect_events(video_log(frames), audio_log([2.02, 4.02, 6.02, 8.02, 10.02]), 5)
        self.assertAlmostEqual(pairs[0][1] - pairs[0][0], 0.02)
        self.assertEqual(len(pairs), 5)

    def test_rejects_missing_extra_and_irregular_events(self):
        video = video_log([2, 4, 6, 8, 10])
        audio = audio_log([2, 4, 6, 8, 10])
        for bad_video, bad_audio in ((video_log([2, 4, 8, 10]), audio), (video, audio_log([2, 4, 6, 8, 9, 10])), (video_log([2, 4, 6, 8, 10.5]), audio), (video_log([2, 4, 3, 8, 10]), audio)):
            with self.assertRaises(ValueError):
                detect_events(bad_video, bad_audio, 5)

    def test_rejects_invalid_crop(self):
        for value in ("0:2:0:0", "1:1:-1:0", "1:1:0:0,scale=1:1"):
            with self.assertRaises(argparse.ArgumentTypeError):
                crop_arg(value)
        self.assertEqual(crop_arg("10:20:3:4"), "10:20:3:4")


if __name__ == "__main__":
    unittest.main()

