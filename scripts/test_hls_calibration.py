import unittest
from check_hls_calibration import check_hls_pulses, check_streams


class HlsPulseTests(unittest.TestCase):
    def test_stream_codecs_and_rates(self):
        video = {"codec_type": "video", "codec_name": "hevc", "r_frame_rate": "60/1"}
        audio = {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000"}
        check_streams([video, audio], "hevc")
        check_streams([{**video, "codec_name": "h264"}, audio], "h264")
        check_streams([{**video, "r_frame_rate": "30/1"}, audio], "hevc", 30)
        with self.assertRaises(ValueError):
            check_streams([{**video, "r_frame_rate": "30/1"}, audio], "hevc")
        with self.assertRaises(ValueError):
            check_streams([video, audio], "h264")
        with self.assertRaises(ValueError):
            check_streams([video, {**audio, "sample_rate": "44100"}], "hevc")

    def test_shared_timestamp_origin_and_small_aac_threshold_variation(self):
        video = " ".join(f"pts_time:{t}" for t in (2.033333, 4.033333, 6.033333, 8.033333, 10.033333))
        audio = " ".join(f"silence_end: {t}" for t in (2.033354, 4.033354, 6.033354, 8.031604, 10.033354, 12.044))
        self.assertEqual(len(check_hls_pulses(video, audio)), 5)

    def test_consecutive_30fps_flash_frames(self):
        video = " ".join(f"pts_time:{t + frame / 30:.6f}" for t in (2, 4, 6, 8, 10) for frame in (0, 1))
        audio = " ".join(f"silence_end: {t}" for t in (2, 4, 6, 8, 10, 12))
        self.assertEqual(len(check_hls_pulses(video, audio, 2, 30)), 5)
        with self.assertRaises(ValueError):
            check_hls_pulses(video, audio, 2, 60)

    def test_rejects_missing_shifted_and_bad_spacing(self):
        video = " ".join(f"pts_time:{t}" for t in (2, 4, 6, 8, 10))
        audio = " ".join(f"silence_end: {t}" for t in (2, 4, 6, 8, 10, 12))
        for bad_video, bad_audio in (("", audio), (video, audio.replace("silence_end: 4", "silence_end: 4.02")), (video.replace("pts_time:6", "pts_time:6.1"), audio)):
            with self.assertRaises(ValueError):
                check_hls_pulses(bad_video, bad_audio)


if __name__ == "__main__":
    unittest.main()


