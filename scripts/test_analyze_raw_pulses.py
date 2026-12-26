import csv
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import math
import struct
import unittest
from analyze_raw_pulses import check_audio_quality, check_initial_guard, find_flashes, find_tones, pair


class PulseTests(unittest.TestCase):
    def make_fixture(self):
        base = 10_000_000_000
        video, frames = bytearray(), []
        for index in range(121):
            t = index / 10
            bright = index in (20, 40, 60, 80, 100)
            video.extend(bytes((255, 255, 255, 255) if bright else (0, 0, 0, 255)))
            frames.append({"frame": str(index), "timestamp_100ns": str(base + index * 1_000_000), "width": "1", "height": "1"})
        audio, packets = bytearray(), []
        for packet in range(1200):
            samples = []
            for i in range(480):
                sample = packet * 480 + i
                active = any(start * 48000 + 1440 <= sample < start * 48000 + 3840 for start in (2, 4, 6, 8, 10))
                value = 0.1 * math.sin(2 * math.pi * sample / 48) if active else 0.0
                samples.extend((value, value))
            audio.extend(struct.pack("<960f", *samples))
            packets.append({"timestamp_100ns": str(base + packet * 100_000), "frames": "480", "frame_offset": str(packet * 480), "device_position": str(packet * 480), "discontinuity": "false", "timestamp_error": "false", "silent": "false"})
        return bytes(video), frames, bytes(audio), packets

    def test_five_known_offsets_and_preceding_gaps(self):
        video, frames, audio, packets = self.make_fixture()
        results = pair(find_flashes(io.BytesIO(video), frames, 200), find_tones(io.BytesIO(audio), packets, 0.02))
        self.assertEqual(len(results), 5)
        for item in results:
            self.assertAlmostEqual(item["audio_minus_video_ms"], 30, delta=5)
            self.assertAlmostEqual(item["preceding_frame_gap_ms"], 100)
            self.assertAlmostEqual(item["video_sampling_interval_ms"][0], 30, delta=5)
            self.assertAlmostEqual(item["video_sampling_interval_ms"][1], 130, delta=5)

    def test_cli_accepts_synthetic_data_and_rejects_discontinuity(self):
        video, frames, audio, packets = self.make_fixture()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            v, a = root / "capture.rgba", root / "capture.raw"
            v.write_bytes(video)
            a.write_bytes(audio)
            for path, rows in ((v.with_suffix(".frames.csv"), frames), (a.with_suffix(".packets.csv"), packets)):
                with path.open("w", newline="", encoding="utf-8") as stream:
                    writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
                    writer.writeheader()
                    writer.writerows(rows)
            script = Path(__file__).with_name("analyze_raw_pulses.py")
            result = subprocess.run([sys.executable, str(script), str(v), str(a)], capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            parsed = json.loads(result.stdout)
            self.assertFalse(parsed["clock_alignment_verified"])
            self.assertAlmostEqual(parsed["events"][0]["audio_minus_video_ms"], 30, delta=5)
            self.assertEqual(len(parsed["events"][0]["video_sampling_interval_ms"]), 2)
            packets[0]["discontinuity"] = "true"
            with a.with_suffix(".packets.csv").open("w", newline="", encoding="utf-8") as stream:
                writer = csv.DictWriter(stream, fieldnames=packets[0].keys())
                writer.writeheader()
                writer.writerows(packets)
            failed = subprocess.run([sys.executable, str(script), str(v), str(a)], capture_output=True, text=True, check=False)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn("discontinuity", failed.stderr)
            accepted = subprocess.run([sys.executable, str(script), str(v), str(a), "--allow-initial-discontinuity"], capture_output=True, text=True, check=False)
            self.assertEqual(accepted.returncode, 0, accepted.stderr)
            self.assertTrue(json.loads(accepted.stdout)["initial_discontinuity_accepted"])
            packets[2]["discontinuity"] = "true"
            with a.with_suffix(".packets.csv").open("w", newline="", encoding="utf-8") as stream:
                writer = csv.DictWriter(stream, fieldnames=packets[0].keys())
                writer.writeheader()
                writer.writerows(packets)
            rejected = subprocess.run([sys.executable, str(script), str(v), str(a), "--allow-initial-discontinuity"], capture_output=True, text=True, check=False)
            self.assertNotEqual(rejected.returncode, 0)
    def test_initial_flag_guard_rejects_timestamp_error_and_later_discontinuity(self):
        row = {"timestamp_100ns": "10000000", "frames": "480"}
        summary = {"audio_flagged_packets": {"discontinuity": [0], "timestamp_error": []}, "max_audio_packet_timing_residual_ms": 0.1}
        guard = check_audio_quality(summary, [row], True)
        self.assertEqual(guard, 12600000)
        check_initial_guard(guard, [(guard, 10)], [guard])
        with self.assertRaises(ValueError):
            check_initial_guard(guard, [(guard - 1, 10)], [guard])
        with self.assertRaises(ValueError):
            check_initial_guard(guard, [(guard, 10)], [guard - 1])
        with self.assertRaises(ValueError):
            check_audio_quality(summary, [row], False)
        summary["audio_flagged_packets"]["discontinuity"] = [0, 3]
        with self.assertRaises(ValueError):
            check_audio_quality(summary, [row], True)
        summary["audio_flagged_packets"] = {"discontinuity": [0], "timestamp_error": [0]}
        with self.assertRaises(ValueError):
            check_audio_quality(summary, [row], True)
    def test_missing_events_and_truncated_streams_fail(self):
        video, frames, audio, packets = self.make_fixture()
        with self.assertRaises(ValueError):
            find_flashes(io.BytesIO(video[:-1]), frames, 200)
        with self.assertRaises(ValueError):
            find_tones(io.BytesIO(audio[:-1]), packets, 0.02)
        with self.assertRaises(ValueError):
            pair([(1, 1)], [1])

    def test_rejects_capture_ending_during_fifth_flash(self):
        video, frames, _, _ = self.make_fixture()
        with self.assertRaisesRegex(ValueError, "ends during a flash"):
            find_flashes(io.BytesIO(video[:101 * 4]), frames[:101], 200)
        flashes = find_flashes(io.BytesIO(video[:102 * 4]), frames[:102], 200)
        self.assertEqual(len(flashes), 5)

    def test_nonfinite_audio_and_initial_flash_fail(self):
        with self.assertRaises(ValueError):
            find_tones(io.BytesIO(struct.pack("<ff", float("nan"), 0.0)), [{"frames": "1", "timestamp_100ns": "1"}], 0.02)
        with self.assertRaises(ValueError):
            find_flashes(io.BytesIO(bytes([255, 255, 255, 255])), [{"width": "1", "height": "1", "timestamp_100ns": "1"}], 200)


if __name__ == "__main__":
    unittest.main()



