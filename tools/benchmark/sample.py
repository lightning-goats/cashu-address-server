"""Sample only the benchmark and disposable PostgreSQL process trees."""
import argparse
from collections import defaultdict
import json
import math
import os
from pathlib import Path
import platform
import subprocess
import time


def percentile(values, fraction):
    ordered = sorted(values)
    return ordered[max(0, math.ceil(len(ordered) * fraction) - 1)] if ordered else None


def tree(root):
    found = {root}
    remaining = [root]
    while remaining:
        pid = remaining.pop()
        try:
            children = Path(f"/proc/{pid}/task/{pid}/children").read_text().split()
        except OSError:
            continue
        for child in map(int, children):
            if child not in found:
                found.add(child)
                remaining.append(child)
    return found


def process_sample(root, cpu):
    memory = 0
    fds = 0
    for pid in tree(root):
        try:
            status = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
            cpu[pid] = int(status[11]) + int(status[12])
            fds += sum(1 for _ in Path(f"/proc/{pid}/fd").iterdir())
            for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
                if line.startswith("Pss:"):
                    memory += int(line.split()[1]) * 1024
                    break
        except OSError:
            continue
    return {"pss_bytes": memory, "file_descriptors": fds}


def aggregate(samples):
    return {
        metric: {
            "sample_count": len(values),
            "p95": percentile(values, 0.95),
            "peak": max(values, default=None),
        }
        for metric, values in samples.items()
    }


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("fixture", type=Path)
parser.add_argument("postgres", type=Path)
parser.add_argument("phases", type=Path)
parser.add_argument("output", type=Path)
args = parser.parse_args()
postgres = int(args.postgres.read_text().splitlines()[0])
cpu_ticks = os.sysconf("SC_CLK_TCK")
all_samples = defaultdict(lambda: defaultdict(lambda: defaultdict(list)))
cpu = defaultdict(dict)
begin = time.time()
env = {**os.environ, "CAS_CAPACITY_PHASE": str(args.phases)}
with subprocess.Popen([str(args.fixture)], stdout=subprocess.PIPE, text=True, env=env) as fixture:
    deadline = time.monotonic() + 120
    while fixture.poll() is None:
        if time.monotonic() > deadline:
            fixture.terminate()
            raise SystemExit("disposable benchmark exceeded its time budget")
        try:
            lines = args.phases.read_text().splitlines()
        except FileNotFoundError:
            lines = []
        phase = lines[-1].split()[0] if lines else "startup"
        for name, pid in (("application_fixture", fixture.pid), ("postgres", postgres)):
            for metric, value in process_sample(pid, cpu[name]).items():
                all_samples[phase][name][metric].append(value)
        time.sleep(0.05)
    output = fixture.communicate()[0]
    if fixture.returncode:
        raise SystemExit(f"fixture returned {fixture.returncode}")

report = json.loads(output)
for phase in report["phases"]:
    samples = phase.pop("samples_ms")
    phase["latency_ms"] = {
        "sample_count": len(samples),
        "p95": percentile(samples, 0.95),
        "p99": percentile(samples, 0.99),
        "peak": max(samples, default=None),
    }
    phase["successful_per_second"] = phase["succeeded"] / phase["elapsed_seconds"]
report["resources"] = {
    "sample_interval_seconds": 0.05,
    "by_phase": {
        phase: {name: aggregate(metrics) for name, metrics in units.items()}
        for phase, units in all_samples.items()
    },
    "sampled_cpu_seconds_by_component": {name: sum(values.values()) / cpu_ticks for name, values in cpu.items()},
}
report["host_class"] = {
    "description": "HOME disposable fixture process and PostgreSQL only",
    "machine": platform.machine(),
    "os": platform.system(),
    "kernel": platform.release(),
    "logical_cpus_available": len(os.sched_getaffinity(0)),
}
report["window_unix"] = {"begin": begin, "end": time.time()}
report["confidence"] = "Measured local execution with a simulated mint and relay. Preliminary only for sizing lg1."
args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
