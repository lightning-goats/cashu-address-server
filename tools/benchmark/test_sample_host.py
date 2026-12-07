"""Check the read-only host probe's calculations and redacted CLI output."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


SCRIPT = Path(__file__).with_name("sample-host.py")
SAMPLER = runpy.run_path(SCRIPT)


class HostSampler(unittest.TestCase):
    def test_rates_omit_new_and_reset_counters(self):
        previous = {"active": 10, "quiet": 2, "reset": 20}
        current = {"active": 20, "quiet": 2, "reset": 5, "new": 12}
        self.assertEqual(SAMPLER["interval_rates"](previous, current, 2), {"active": 5, "quiet": 0})
        self.assertEqual(SAMPLER["interval_rates"](previous, current, 0), {})

    def test_summaries_preserve_baseline_and_report_peak(self):
        result = SAMPLER["summarize"]([3, 1, 9, 2])
        self.assertEqual(result, {"baseline": 3, "minimum": 1, "p95": 9, "peak": 9, "sample_count": 4})

    def command(self, *args):
        return [sys.executable, SCRIPT, "--revision", "e" * 40,
                "--host-class", "disposable", "--workload", "quiet", *args]

    def test_local_cli_prints_aggregate_metrics_without_paths_or_interface_names(self):
        with TemporaryDirectory() as root:
            raw = subprocess.check_output(self.command(
                "--samples", "2", "--interval", "1", "--filesystem", f"scratch={root}",
                "--network", "quietnet=lo", "--disk", "missing=not-a-block-device",
            ), text=True)
            report = json.loads(raw)
            self.assertNotIn(root, raw)
            self.assertNotIn('"lo"', raw)
            self.assertNotIn("not-a-block-device", raw)
            self.assertEqual(report["sample_count"], 2)
            self.assertEqual(report["metrics"]["fs.scratch.available_bytes"]["sample_count"], 2)
            self.assertEqual(report["metrics"]["network.quietnet.egress_bytes_per_second"]["sample_count"], 1)
            self.assertEqual(report["unavailable_labels"]["disk"], ["missing"])

    def test_cli_rejects_unbounded_sampling_and_device_path(self):
        for args in (("--samples", "120", "--interval", "60"), ("--disk", "sample=../device")):
            with self.subTest(args=args):
                result = subprocess.run(self.command(*args), capture_output=True, timeout=3)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()
