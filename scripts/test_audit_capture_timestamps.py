import unittest
from audit_capture_timestamps import audit


def video(t, index, width=2):
    return {"frame": str(index), "timestamp_100ns": str(t), "width": str(width), "height": "2"}


def audio(t, offset, discontinuity="false", timestamp_error="false"):
    return {"frame_offset": str(offset), "frames": "480", "device_position": str(offset),
            "timestamp_100ns": str(t), "discontinuity": discontinuity,
            "silent": "false", "timestamp_error": timestamp_error}


class AuditTests(unittest.TestCase):
    def test_overlap_and_flags_are_reported(self):
        frames = [video(t, i) for i, t in enumerate((1000000, 1100000, 1200000, 1300000))]
        packets = [audio(1050000, 0, "true"), audio(1150000, 480, timestamp_error="true"), audio(1250000, 960)]
        result = audit(frames, 4 * 2 * 2 * 4, packets, 3 * 480 * 8)
        self.assertEqual(result["video_frames_in_overlap"], 3)
        self.assertEqual(result["audio_flagged_packets"]["discontinuity"], [0])
        self.assertEqual(result["audio_flagged_packets"]["timestamp_error"], [1])
        self.assertFalse(result["clock_alignment_verified"])
        self.assertIsNone(result["video_qpc_observation"])
        self.assertAlmostEqual(result["max_audio_packet_timing_residual_ms"], 0)
        self.assertEqual(result["audio_device_position"]["estimated_units_per_second"], 48000)

    def test_device_position_uses_device_units_not_output_samples(self):
        frames = [video(t, i) for i, t in enumerate((1000000, 1100000, 1200000, 1300000))]
        packets = [audio(1050000, 0), audio(1150000, 480), audio(1250000, 960)]
        for row, position in zip(packets, (5000, 5441, 5882)):
            row["device_position"] = str(position)
        result = audit(frames, 64, packets, 11520)
        self.assertEqual(result["audio_device_position"]["estimated_units_per_second"], 44100)
        self.assertEqual(result["audio_device_position"]["nonincreasing_steps"], 0)
        packets[2]["device_position"] = "5400"
        result = audit(frames, 64, packets, 11520)
        self.assertEqual(result["audio_device_position"]["nonincreasing_steps"], 1)
        self.assertIsNone(result["audio_device_position"]["estimated_units_per_second"])

    def test_qpc_observations_report_age_and_future_values(self):
        frames = [video(t, i) for i, t in enumerate((1000000, 1100000, 1200000))]
        packets = [audio(1050000, 0), audio(1150000, 480)]
        for row, value in zip(frames, (1010000, 1090000, 1230000)):
            row["observed_qpc_100ns"] = str(value)
        for row, value in zip(packets, (1070000, 1170000)):
            row["observed_qpc_100ns"] = str(value)
        result = audit(frames, 48, packets, 7680)
        self.assertEqual(result["video_qpc_observation"]["min_age_ms"], -1.0)
        self.assertEqual(result["video_qpc_observation"]["max_age_ms"], 3.0)
        self.assertEqual(result["video_qpc_observation"]["source_in_future_count"], 1)
        self.assertEqual(result["audio_qpc_observation"]["max_age_ms"], 2.0)
        self.assertFalse(result["clock_alignment_verified"])
        del frames[1]["observed_qpc_100ns"]
        with self.assertRaises(ValueError):
            audit(frames, 48, packets, 7680)
        frames[1]["observed_qpc_100ns"] = "1"
        with self.assertRaises(ValueError):
            audit(frames, 48, packets, 7680)

    def test_rejects_corrupt_and_nonoverlapping_inputs(self):
        frames = [video(t, i) for i, t in enumerate((1000000, 1100000, 1200000))]
        packets = [audio(1050000, 0), audio(1150000, 480)]
        bad_cases = [
            (frames, 1, packets, 7680),
            (frames, 48, packets, 1),
            ([frames[1], frames[0]], 32, packets, 7680),
            (frames, 48, [audio(1050000, 0), audio(1150000, 500)], 7680),
            (frames, 48, [audio(2050000, 0), audio(2150000, 480)], 7680),
            (frames, 48, [audio(1050000, 0, "unknown"), audio(1150000, 480)], 7680),
        ]
        for case in bad_cases:
            with self.subTest(case=case), self.assertRaises(ValueError):
                audit(*case)


if __name__ == "__main__":
    unittest.main()
