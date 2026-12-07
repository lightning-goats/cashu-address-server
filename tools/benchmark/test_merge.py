"""Check that the capacity report requires measured evidence for a fit decision."""
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


class CapacityMerge(unittest.TestCase):
    def setUp(self):
        self.dimensions = ("cpu_cores", "ram_bytes", "disk_bytes", "iops", "egress_bytes_per_second")
        self.capacity = dict.fromkeys(self.dimensions, 100)

    def observation(self, peak):
        return {
            "measured_joint_window": {"begin": 1700000000, "end": 1700000600, "sample_count": 10},
            "joint_peak": dict.fromkeys(self.dimensions, peak),
            "gates": dict.fromkeys(
                ("edge_latency_ok", "memory_pressure_ok", "backup_restore_space_ok", "backlog_drain_ok"),
                True,
            ),
        }

    def merge(self, report=None):
        with TemporaryDirectory() as root:
            app = Path(root) / "application.json"
            app.write_text(json.dumps({
                "revision": "fixture-build",
                "storage": {"approximate_database_bytes_per_payment": 100, "journal_bytes_per_payment": 20},
            }))
            command = [sys.executable, Path(__file__).with_name("merge.py"), app]
            if report is not None:
                inputs = Path(root) / "lg1.json"
                inputs.write_text(json.dumps(report))
                command.extend(("--lg1", inputs))
            return json.loads(subprocess.check_output(command))

    def test_missing_host_evidence_leaves_both_decisions_unknown(self):
        result = self.merge()
        self.assertEqual(result["hardware_decisions"], {"pilot": "UNKNOWN", "future": "UNKNOWN"})
        self.assertIn("measured_joint_window", result["scenarios"]["edge_cas"]["evidence_needed"])

    def test_complete_scenarios_and_separate_storage(self):
        edge, pilot, future = (self.observation(peak) for peak in (60, 80, 75))
        future["gates"]["backlog_drain_ok"] = False
        result = self.merge({
            "capacity": self.capacity,
            "scenarios": {"edge": edge, "edge_cas": pilot, "edge_cas_mint": future},
            "storage_projection": {"payments_per_day": 10},
        })
        self.assertEqual(result["scenarios"]["edge"]["hardware_fit"], "FIT")
        self.assertEqual(result["hardware_decisions"], {"pilot": "CONDITIONAL", "future": "INSUFFICIENT"})
        self.assertEqual(result["scenarios"]["edge_cas"]["margin"]["cpu_cores"]["remaining"], 20)
        projected = result["storage_projection_months"]["12"]
        self.assertEqual(projected["database_bytes"], 365000)
        self.assertEqual(projected["independent_journal_bytes"], 73000)
        self.assertEqual(projected["working_data_bytes"], 438000)

    def test_untyped_gates_and_nonfinite_or_missing_measurements_cannot_pass(self):
        pilot = self.observation(40)
        pilot["gates"]["edge_latency_ok"] = "false"
        pilot["joint_peak"]["ram_bytes"] = True
        pilot["joint_peak"]["iops"] = float("nan")
        pilot["measured_joint_window"]["sample_count"] = 0
        self.capacity["disk_bytes"] = float("inf")
        result = self.merge({"capacity": self.capacity, "scenarios": {"edge_cas": pilot}})
        self.assertEqual(result["hardware_decisions"]["pilot"], "UNKNOWN")
        self.assertEqual(set(result["scenarios"]["edge_cas"]["evidence_needed"]), {
            "gates.edge_latency_ok", "measured_joint_window", "joint_peak.ram_bytes",
            "capacity.disk_bytes", "joint_peak.iops",
        })


if __name__ == "__main__":
    unittest.main()
