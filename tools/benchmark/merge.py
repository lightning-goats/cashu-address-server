"""Combine the HOME application evidence with measured lg1 scenario peaks."""
import argparse
import json
from pathlib import Path


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("application", type=Path)
parser.add_argument("--lg1", type=Path)
parser.add_argument("--home-mint", type=Path)
parser.add_argument("--reserve-fraction", type=float, default=0.25)
args = parser.parse_args()
if not 0 < args.reserve_fraction < 1:
    parser.error("reserve fraction must be between zero and one")

application = json.loads(args.application.read_text())
lg1 = json.loads(args.lg1.read_text()) if args.lg1 else {}
mint = json.loads(args.home_mint.read_text()) if args.home_mint else {}
dimensions = ("cpu_cores", "ram_bytes", "disk_bytes", "iops", "egress_bytes_per_second")
gates = ("edge_latency_ok", "memory_pressure_ok", "backup_restore_space_ok", "backlog_drain_ok")
scenarios = {}

for name in ("edge", "edge_cas", "edge_cas_mint"):
    capacity = lg1.get("capacity", {})
    joint = lg1.get("scenarios", {}).get(name, {})
    peaks = joint.get("joint_peak", {})
    margin = {}
    for dim in dimensions:
        available, observed = capacity.get(dim), peaks.get(dim)
        if isinstance(available, (int, float)) and available > 0 and isinstance(observed, (int, float)) and observed >= 0:
            margin[dim] = {
                "available": available,
                "joint_peak": observed,
                "remaining": available - observed,
                "remaining_fraction": (available - observed) / available,
            }
    checks = joint.get("gates", {})
    if not joint.get("measured_joint_window") or len(margin) != len(dimensions) or any(key not in checks for key in gates):
        decision = "UNKNOWN"
    elif any(not checks[key] for key in gates) or any(value["remaining"] <= 0 for value in margin.values()):
        decision = "INSUFFICIENT"
    elif any(value["remaining_fraction"] < args.reserve_fraction for value in margin.values()):
        decision = "CONDITIONAL"
    else:
        decision = "FIT"
    scenarios[name] = {"hardware_fit": decision, "margin": margin, "gates": checks}

storage = {}
assumptions = lg1.get("storage_projection", {})
rate = assumptions.get("payments_per_day")
if isinstance(rate, (int, float)) and rate >= 0:
    measurements = application["storage"]
    durable_per_payment = measurements["approximate_database_bytes_per_payment"] + measurements["journal_bytes_per_payment"]
    for months, days in ((6, 183), (12, 365)):
        storage[str(months)] = {
            "working_data_bytes": int(durable_per_payment * rate * days),
            "payments_per_day": rate,
            "excluded": ["WAL policy", "logs", "backups", "release artifacts", "restore scratch", "retry history growth"],
        }

print(json.dumps({
    "application_revision": application["revision"],
    "lg1_revision": lg1.get("revision"),
    "home_mint_revision": mint.get("revision"),
    "hardware_decisions": {"pilot": scenarios["edge_cas"]["hardware_fit"],
                           "future": scenarios["edge_cas_mint"]["hardware_fit"]},
    "scenarios": scenarios,
    "candidate_reserve_fraction": args.reserve_fraction,
    "storage_projection_months": storage,
    "basis": "Measured joint peaks only. HOME component data and independent percentiles are not substituted for lg1 measurements.",
}, indent=2))
