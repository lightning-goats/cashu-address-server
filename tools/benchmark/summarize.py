"""Render a shareable application capacity summary from measured fixture data."""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("application", type=Path)
args = parser.parse_args()
report = json.loads(args.application.read_text())
when = datetime.fromtimestamp(report["window_unix"]["begin"], timezone.utc).isoformat()
host = report["host_class"]
storage = report["storage"]
print("# HOME application capacity handoff")
print(f"\nFixture run {when}, revision `{report['revision']}`.")
print(f"The local {host['machine']} runner had {host['logical_cpus_available']} available logical CPUs and a {host['fixture_filesystem']} fixture filesystem.")
print("The application and PostgreSQL were measured with simulated mint and relay providers.")
print("\n| Workload | Concurrency | Samples | Successes | Other responses | p95 ms | p99 ms | Elapsed s |")
print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
for item in report["phases"]:
    value = item["latency_ms"]
    print(f"| {item['workload']} | {item['concurrency']} | {item['count']} | {item['succeeded']} | "
          f"{item['errors']} | {value['p95'] or 0:.2f} | {value['p99'] or 0:.2f} | {item['elapsed_seconds']:.3f} |")
print()
for component in ("application_fixture", "postgres"):
    values = [group[component] for group in report["resources"]["by_phase"].values() if component in group]
    print(f"- {component} sampled peak PSS {max(sample['pss_bytes']['peak'] for sample in values)/1048576:.1f} MiB"
          f", peak file descriptors {max(sample['file_descriptors']['peak'] for sample in values)}.")
print(f"- Issuance and retained delivery data covered {report['successful_payments']} synthetic settlements."
      f" Database growth averaged {storage['approximate_database_bytes_per_payment']:.0f} bytes per settlement;"
      f" the encrypted journal averaged {storage['journal_bytes_per_payment']:.0f} bytes.")
print(f"- The fixture generated {storage['wal_generated_bytes']:,} bytes of PostgreSQL WAL."
      f" The logical backup was {storage['backup_archive_bytes']:,} bytes."
      f" Restored issuance row counts matched in {storage['restore_seconds']:.3f} seconds.")
print("\nThe overload phase includes bounded admission rejections. The refusal and catch-up phases use a simulated relay and advance the retry horizon.")
print("Pilot hardware fit and future mint placement are UNKNOWN pending the measured lg1 and HOME mint inputs.")
