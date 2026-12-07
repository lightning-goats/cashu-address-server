"""Retain dependency identities and versions while omitting build-host paths."""
import json
import sys

cargo = json.load(sys.stdin)
packages = [
    {field: entry.get(field) for field in ("name", "version", "source", "license")}
    for entry in cargo["packages"]
]
print(json.dumps(sorted(packages, key=lambda item: (item["name"], item["version"])), indent=2))
