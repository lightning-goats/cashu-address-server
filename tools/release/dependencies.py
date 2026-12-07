"""Inventory packages and features observed in the application binary build."""
import json
from pathlib import Path
import sys

metadata = json.load(sys.stdin)
root_id = metadata["resolve"]["root"]
compiled = {}
build_succeeded = False
saw_executable = False

with Path(sys.argv[1]).open(encoding="utf-8") as messages:
    for line in messages:
        if not line.lstrip().startswith("{"):
            continue
        message = json.loads(line)
        if message["reason"] == "build-finished":
            build_succeeded = message["success"]
        if message["reason"] != "compiler-artifact":
            continue
        package_id = message["package_id"]
        target = message["target"]
        if package_id == root_id and target["name"] == "cashu-address-server" and "bin" in target["kind"]:
            saw_executable = bool(message["executable"])
        artifact = (target["name"], tuple(sorted(target["kind"])), tuple(sorted(message["features"])))
        compiled.setdefault(package_id, set()).add(artifact)

if not build_succeeded or not saw_executable:
    sys.exit("Cargo output must contain a successful cashu-address-server binary build")

packages = []
by_id = {package["id"]: package for package in metadata["packages"]}
for package_id, artifacts in compiled.items():
    entry = by_id.get(package_id)
    if entry is None:
        sys.exit("Cargo metadata omitted a package present in the build")
    item = {field: entry[field] for field in ("name", "version", "source", "license")}
    item["artifacts"] = [
        {"target": target, "kind": kind, "features": features}
        for target, kind, features in sorted(artifacts)
    ]
    packages.append(item)

print(json.dumps(sorted(packages, key=lambda item: (item["name"], item["version"], item["source"] or "")), indent=2))
