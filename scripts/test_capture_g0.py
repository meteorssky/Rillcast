import subprocess
import sys
import time
import unittest
from capture_g0 import coordinate


def worker(marker, delay=0.25, exit_code=0):
    script = ("import sys,time; "
              f"print({marker!r}, file=sys.stderr, flush=True); "
              f"time.sleep({delay}); sys.exit({exit_code})")
    return [sys.executable, "-u", "-c", script]


class CaptureCoordinatorTests(unittest.TestCase):
    def test_waits_for_both_ready_and_successful_exit(self):
        messages = []
        coordinate({"screen": worker("G0_SCREEN_READY"), "audio": worker("G0_AUDIO_READY")},
                   duration=2, ready_timeout=1, min_remaining=0.1, min_run_after_ready=0.1, notify=messages.append)
        self.assertTrue(any("Both capture streams are ready" in line for line in messages))

    def test_timeout_terminates_workers(self):
        started = time.monotonic()
        with self.assertRaisesRegex(RuntimeError, "readiness timed out"):
            coordinate({"screen": worker("G0_SCREEN_READY", 10), "audio": worker("not-ready", 10)},
                       duration=2, ready_timeout=0.2, min_remaining=0.1, min_run_after_ready=0.1, notify=lambda _: None)
        self.assertLess(time.monotonic() - started, 5)

    def test_worker_error_and_premature_exit_are_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "worker failed"):
            coordinate({"screen": worker("G0_SCREEN_READY", 0.2, 2), "audio": worker("G0_AUDIO_READY", 10)},
                       duration=2, ready_timeout=1, min_remaining=0.1, min_run_after_ready=0.05, notify=lambda _: None)
        with self.assertRaisesRegex(RuntimeError, "too soon"):
            coordinate({"screen": worker("G0_SCREEN_READY", 0.1), "audio": worker("G0_AUDIO_READY", 0.1)},
                       duration=2, ready_timeout=1, min_remaining=0.1, min_run_after_ready=1, notify=lambda _: None)

    def test_no_remaining_time_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "not enough capture time"):
            coordinate({"screen": worker("G0_SCREEN_READY"), "audio": worker("G0_AUDIO_READY")},
                       duration=0.1, ready_timeout=1, min_remaining=1, min_run_after_ready=0, notify=lambda _: None)

    def test_ready_worker_exiting_before_other_ready_does_not_announce(self):
        messages = []
        delayed = [sys.executable, "-u", "-c", "import time,sys; time.sleep(.5); print('G0_AUDIO_READY', file=sys.stderr, flush=True); time.sleep(1)"]
        with self.assertRaisesRegex(RuntimeError, "exited before both streams"):
            coordinate({"screen": worker("G0_SCREEN_READY", 0.1), "audio": delayed},
                       duration=3, ready_timeout=2, min_remaining=0, min_run_after_ready=0, notify=messages.append)
        self.assertFalse(any("Both capture streams are ready" in line for line in messages))


if __name__ == "__main__":
    unittest.main()
