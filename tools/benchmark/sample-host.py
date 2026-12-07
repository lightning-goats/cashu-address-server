#!/usr/bin/env python3
"""Collect bounded, read-only Linux capacity observations."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess
import time


PROC = Path("/proc")
CGROUP = Path("/sys/fs/cgroup")
CLK_TCK = os.sysconf("SC_CLK_TCK")
LABEL = re.compile(r"[a-z][a-z0-9_-]{0,31}\Z")
DEVICE = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.:-]*\Z")


def read(path):
    try:
        return path.read_text()
    except OSError:
        return ""


def fields(path):
    return {row[0].rstrip(":"): row[1:] for line in read(path).splitlines()
            if len(row := line.split()) > 1}


def collect_host(gauges, counters):
    cpu = fields(PROC / "stat").get("cpu", [])
    if len(cpu) >= 8:
        ticks = [int(item) for item in cpu[:8]]
        counters["cpu_busy_cores"] = sum(ticks[index] for index in (0, 1, 2, 5, 6)) / CLK_TCK
        counters["cpu_iowait_cores"] = ticks[4] / CLK_TCK
        counters["cpu_steal_cores"] = ticks[7] / CLK_TCK
    memory = fields(PROC / "meminfo")
    for key, metric in (("MemTotal", "ram_total_bytes"), ("MemAvailable", "ram_available_bytes"),
                        ("SwapTotal", "swap_total_bytes"), ("SwapFree", "swap_free_bytes")):
        if key in memory:
            gauges[metric] = int(memory[key][0]) * 1024
    handles = read(PROC / "sys/fs/file-nr").split()
    if len(handles) == 3:
        gauges["file_handles_allocated"] = int(handles[0])
        gauges["file_handles_limit"] = int(handles[2])
    vm = fields(PROC / "vmstat")
    if "oom_kill" in vm:
        gauges["oom_kills_total"] = int(vm["oom_kill"][0])
    for resource in ("cpu", "memory", "io"):
        for level, averages in fields(PROC / "pressure" / resource).items():
            if resource == "cpu" and level == "full":
                continue
            average = next((item for item in averages if item.startswith("avg10=")), None)
            if average:
                gauges[f"psi_{resource}_{level}_avg10_percent"] = float(average.removeprefix("avg10="))


def collect_storage(gauges, counters, filesystems, disks):
    for label, path in filesystems.items():
        try:
            stats = os.statvfs(path)
        except OSError:
            continue
        gauges[f"fs.{label}.total_bytes"] = stats.f_frsize * stats.f_blocks
        gauges[f"fs.{label}.available_bytes"] = stats.f_frsize * stats.f_bavail
        gauges[f"fs.{label}.available_inodes"] = stats.f_favail
    wanted = {device: label for label, device in disks.items()}
    if not wanted:
        return
    for line in read(PROC / "diskstats").splitlines():
        row = line.split()
        if len(row) < 14 or row[2] not in wanted:
            continue
        label = wanted[row[2]]
        prefix = f"disk.{label}"
        values = [int(item) for item in row[3:14]]
        counters[f"{prefix}.read_ios_per_second"] = values[0]
        counters[f"{prefix}.write_ios_per_second"] = values[4]
        counters[f"{prefix}.read_bytes_per_second"] = values[2] * 512
        counters[f"{prefix}.write_bytes_per_second"] = values[6] * 512
        counters[f"{prefix}.read_write_ms_per_second"] = values[3] + values[7]
        gauges[f"{prefix}.requests_in_flight"] = values[8]


def collect_network(counters, interfaces):
    for label, interface in interfaces.items():
        stats = Path("/sys/class/net") / interface / "statistics"
        for direction, basename in (("ingress", "rx_bytes"), ("egress", "tx_bytes")):
            value = read(stats / basename).strip()
            if value.isdecimal():
                counters[f"network.{label}.{direction}_bytes_per_second"] = int(value)


def unit_cgroup(unit):
    try:
        result = subprocess.run(
            ["systemctl", "show", "--property=ControlGroup", "--value", "--", unit],
            capture_output=True, text=True, timeout=2, check=True,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    path = result.stdout.strip()
    if not path.startswith("/") or path == "/":
        return None
    directory = (CGROUP / path.lstrip("/")).resolve()
    return directory if directory.is_relative_to(CGROUP) and directory.is_dir() else None


def collect_units(gauges, counters, units):
    for label, directory in units.items():
        if directory is None:
            continue
        prefix = f"unit.{label}"
        for name, metric in (("memory.current", "memory_bytes"), ("pids.current", "tasks")):
            value = read(directory / name).strip()
            if value.isdecimal():
                gauges[f"{prefix}.{metric}"] = int(value)
        cpu = fields(directory / "cpu.stat")
        if "usage_usec" in cpu:
            counters[f"{prefix}.cpu_cores"] = int(cpu["usage_usec"][0]) / 1_000_000
        events = fields(directory / "memory.events")
        if "oom_kill" in events:
            gauges[f"{prefix}.oom_kills_total"] = int(events["oom_kill"][0])
        limits = []
        for parent in (directory, *directory.parents):
            if not parent.is_relative_to(CGROUP):
                break
            pair = read(parent / "cpu.max").split()
            if len(pair) == 2 and pair[0].isdecimal() and int(pair[1]) > 0:
                limits.append(int(pair[0]) / int(pair[1]))
        if limits:
            gauges[f"{prefix}.observed_cpu_quota_cores"] = min(limits)


def summarize(values):
    ordered = sorted(values)
    return {
        "baseline": values[0],
        "minimum": ordered[0],
        "p95": ordered[math.ceil(0.95 * len(ordered)) - 1],
        "peak": ordered[-1],
        "sample_count": len(values),
    }


def interval_rates(previous, current, elapsed):
    return {name: (value - previous[name]) / elapsed for name, value in current.items()
            if name in previous and value >= previous[name] and elapsed > 0}


def selections(parser, values, predicate):
    result = {}
    for entry in values:
        label, _, value = entry.partition("=")
        if not LABEL.fullmatch(label) or label in result or not predicate(value):
            parser.error("use distinct LABEL=VALUE selections")
        result[label] = value
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True, help="Full Git revision of the sampler")
    parser.add_argument("--host-class", required=True, choices=("lg1", "home", "disposable"))
    parser.add_argument("--workload", required=True,
                        choices=("quiet", "streaming", "backup", "restart", "catch-up", "mixed"))
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--interval", type=float, default=5)
    parser.add_argument("--filesystem", action="append", default=[], metavar="LABEL=ABSOLUTE_PATH")
    parser.add_argument("--disk", action="append", default=[], metavar="LABEL=DEVICE_NAME")
    parser.add_argument("--network", action="append", default=[], metavar="LABEL=INTERFACE")
    parser.add_argument("--unit", action="append", default=[], metavar="LABEL=SYSTEMD_UNIT")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.revision):
        parser.error("pass the sampler's full Git revision")
    if not (2 <= args.samples <= 120 and 1 <= args.interval <= 60
            and (args.samples - 1) * args.interval <= 900):
        parser.error("use 2–120 samples, intervals of 1–60 seconds and a window no longer than 15 minutes")
    if any(len(group) > 8 for group in (args.filesystem, args.disk, args.network, args.unit)):
        parser.error("choose at most eight items of each kind")
    filesystems = selections(parser, args.filesystem, lambda value: Path(value).is_absolute())
    disks = selections(parser, args.disk, DEVICE.fullmatch)
    interfaces = selections(parser, args.network, DEVICE.fullmatch)
    if len(set(disks.values())) != len(disks) or len(set(interfaces.values())) != len(interfaces):
        parser.error("select each disk or network interface once")
    requested_units = selections(parser, args.unit, lambda value: re.fullmatch(
        r"[A-Za-z0-9_.@-]+\.(service|slice)", value) is not None and not value.startswith("-"))
    units = {label: unit_cgroup(unit) for label, unit in requested_units.items()}

    series = {}
    begin = time.time()
    previous_time, previous_counters = None, {}
    for index in range(args.samples):
        now = time.monotonic()
        gauges, counters = {}, {}
        collect_host(gauges, counters)
        collect_storage(gauges, counters, filesystems, disks)
        collect_network(counters, interfaces)
        collect_units(gauges, counters, units)
        if previous_time is not None:
            rates = interval_rates(previous_counters, counters, now - previous_time)
            gauges.update(rates)
            for label in disks:
                prefix = f"disk.{label}"
                read_rate = rates.get(f"{prefix}.read_ios_per_second")
                write_rate = rates.get(f"{prefix}.write_ios_per_second")
                elapsed_ms = rates.get(f"{prefix}.read_write_ms_per_second")
                if (
                    read_rate is not None and write_rate is not None
                    and elapsed_ms is not None and read_rate + write_rate > 0
                ):
                    gauges[f"{prefix}.mean_read_write_ms_per_io"] = elapsed_ms / (read_rate + write_rate)
        previous_time, previous_counters = now, counters
        for metric, value in gauges.items():
            series.setdefault(metric, []).append(value)
        if index + 1 < args.samples:
            time.sleep(args.interval)
    end = time.time()
    print(json.dumps({
        "revision": args.revision,
        "host_class": args.host_class,
        "workload": args.workload,
        "window_unix": {"begin": begin, "end": end},
        "sample_count": args.samples,
        "interval_seconds": args.interval,
        "logical_cpus_available_to_sampler": len(os.sched_getaffinity(0)),
        "unavailable_labels": {
            kind: [label for label in selected if not any(metric.startswith(f"{kind}.{label}.") for metric in series)]
            for kind, selected in (("fs", filesystems), ("disk", disks), ("network", interfaces), ("unit", units))
        },
        "metrics": {metric: summarize(values) for metric, values in sorted(series.items())},
        "confidence": "Observed host counters from a bounded read-only window. Review the workload and metric sample counts.",
    }, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
