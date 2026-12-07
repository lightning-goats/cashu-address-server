"""Combine the HOME application evidence with measured lg1 scenario peaks."""
import argparse
import json
import math
from pathlib import Path


def object_value(value):
    return value if isinstance(value, dict) else {}


def measured_number(value):
    return type(value) in (int, float) and 0 <= value <= (1 << 64) - 1


def valid_window(window):
    begin, end = window.get("begin"), window.get("end")
    count = window.get("sample_count")
    return (
        measured_number(begin)
        and measured_number(end)
        and begin < end
        and type(count) is int
        and count > 0
    )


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
mint = object_value(json.loads(args.home_mint.read_text())) if args.home_mint else {}
lg1 = object_value(lg1)
dimensions = ("cpu_cores", "ram_bytes", "disk_bytes", "iops", "egress_bytes_per_second")
gates = ("edge_latency_ok", "memory_pressure_ok", "backup_restore_space_ok", "backlog_drain_ok")
scenarios = {}

capacity = object_value(lg1.get("capacity"))
observations = object_value(lg1.get("scenarios"))
for name in ("edge", "edge_cas", "edge_cas_mint"):
    joint = object_value(observations.get(name))
    peaks = object_value(joint.get("joint_peak"))
    margin = {}
    missing = []
    for dim in dimensions:
        available, observed = capacity.get(dim), peaks.get(dim)
        capacity_ok = measured_number(available) and available > 0
        peak_ok = measured_number(observed)
        if not capacity_ok:
            missing.append(f"capacity.{dim}")
        if not peak_ok:
            missing.append(f"joint_peak.{dim}")
        if not (capacity_ok and peak_ok):
            continue
        remaining = available - observed
        fraction = remaining / available
        if not math.isfinite(fraction):
            missing.append(f"margin.{dim}")
            continue
        margin[dim] = {
            "available": available,
            "joint_peak": observed,
            "remaining": remaining,
            "remaining_fraction": fraction,
        }
    provided_checks = object_value(joint.get("gates"))
    checks = {key: provided_checks[key] for key in gates if type(provided_checks.get(key)) is bool}
    missing.extend(f"gates.{key}" for key in gates if key not in checks)
    window = object_value(joint.get("measured_joint_window"))
    if not valid_window(window):
        missing.append("measured_joint_window")
        window = None
    else:
        window = {key: window[key] for key in ("begin", "end", "sample_count")}
    if missing:
        decision = "UNKNOWN"
    elif any(not checks[key] for key in gates) or any(value["remaining"] <= 0 for value in margin.values()):
        decision = "INSUFFICIENT"
    elif any(value["remaining_fraction"] < args.reserve_fraction for value in margin.values()):
        decision = "CONDITIONAL"
    else:
        decision = "FIT"
    scenarios[name] = {
        "hardware_fit": decision,
        "margin": margin,
        "gates": checks,
        "measured_joint_window": window,
        "evidence_needed": missing,
    }

storage = {}
assumptions = object_value(lg1.get("storage_projection"))
rate = assumptions.get("payments_per_day")
if measured_number(rate):
    measurements = application["storage"]
    for months, days in ((6, 183), (12, 365)):
        database = int(measurements["approximate_database_bytes_per_payment"] * rate * days)
        journal = int(measurements["journal_bytes_per_payment"] * rate * days)
        storage[str(months)] = {
            "working_data_bytes": database + journal,
            "database_bytes": database,
            "independent_journal_bytes": journal,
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
}, indent=2, allow_nan=False))
