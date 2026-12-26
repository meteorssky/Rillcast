import json
from pathlib import Path
import subprocess
import sys
import unittest


@unittest.skipUnless(sys.platform == "win32", "Windows process counters required")
class ProcessSamplingTests(unittest.TestCase):
    def test_samples_child_and_rejects_missing_root(self):
        script = Path(__file__).with_name("measure-g0-process.ps1")
        worker = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(25)"],
                                  creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            result = subprocess.run(["powershell", "-NoProfile", "-File", str(script),
                                     "-RootProcessId", str(worker.pid), "-Seconds", "4", "-IntervalMs", "250"],
                                    capture_output=True, text=True, timeout=20, check=True)
            samples = json.loads(result.stdout)["samples"]
            self.assertGreaterEqual(len(samples), 2)
            self.assertGreaterEqual(samples[0]["observed_processes"], 1)
            self.assertGreater(samples[0]["working_set_bytes"], 0)
            self.assertIsNone(samples[0]["cpu_percent_one_core"])
            self.assertTrue(any(item["cpu_percent_one_core"] is not None for item in samples[1:]))
        finally:
            worker.terminate()
            worker.wait(timeout=5)
        missing = subprocess.run(["powershell", "-NoProfile", "-File", str(script),
                                  "-RootProcessId", "2147483647", "-Seconds", "2"],
                                 capture_output=True, text=True, timeout=12, check=False)
        self.assertNotEqual(missing.returncode, 0)

    def test_gpu_sampler_handles_counter_availability(self):
        script = Path(__file__).with_name("measure-g0-gpu.ps1")
        missing = subprocess.run(["powershell", "-NoProfile", "-File", str(script),
                                  "-RootProcessId", "2147483647"], capture_output=True, text=True,
                                 timeout=12, check=False)
        self.assertNotEqual(missing.returncode, 0)
        available = subprocess.run(["powershell", "-NoProfile", "-Command",
                                    "Get-Counter '\\GPU Engine(*)\\Utilization Percentage' -ErrorAction Stop | Out-Null"],
                                   capture_output=True, text=True, timeout=20, check=False)
        if available.returncode:
            self.skipTest("GPU engine counters unavailable on this runner")
        worker = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"],
                                  creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            result = subprocess.run(["powershell", "-NoProfile", "-File", str(script),
                                     "-RootProcessId", str(worker.pid)], capture_output=True, text=True,
                                    timeout=20, check=True)
            report = json.loads(result.stdout)
            self.assertGreaterEqual(report["observed_processes"], 1)
            self.assertEqual(len(report["samples"]), 2)
            self.assertTrue(all("matched_counter_instances" in item for item in report["samples"]))
        finally:
            worker.terminate()
            worker.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()
