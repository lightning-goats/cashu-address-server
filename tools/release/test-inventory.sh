#!/usr/bin/env bash
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd "$here/../.."
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
cargo metadata --locked --format-version=1 --filter-platform host-tuple > "$root/metadata.json"

for run in first repeat; do
    cargo build --locked --bin cashu-address-server --message-format=json-render-diagnostics > "$root/$run.jsonl"
    python3 "$here/dependencies.py" "$root/$run.jsonl" < "$root/metadata.json" > "$root/$run.json"
done
cmp "$root/first.json" "$root/repeat.json"

python3 - "$root/first.json" <<'PY'
import json
from pathlib import Path
import sys

contents = Path(sys.argv[1]).read_text()
packages = json.loads(contents)
by_name = {package["name"]: package for package in packages}
assert {"cashu-address-server", "sqlx-postgres", "sqlx-macros", "cc"} <= by_name.keys()
assert not {"instant", "libsqlite3-sys", "rsa", "sqlx-mysql", "sqlx-sqlite"} & by_name.keys()
assert any("bin" in artifact["kind"] for artifact in by_name["cashu-address-server"]["artifacts"])
assert any("proc-macro" in artifact["kind"] for artifact in by_name["sqlx-macros"]["artifacts"])
assert not any(key in contents for key in ("manifest_path", "src_path", "file://", "/target/"))
PY

sed '/"reason":"build-finished"/d' "$root/first.jsonl" > "$root/incomplete.jsonl"
if python3 "$here/dependencies.py" "$root/incomplete.jsonl" < "$root/metadata.json" > "$root/incomplete.json"; then
    echo "An incomplete Cargo build was accepted" >&2
    exit 1
fi
[[ ! -s "$root/incomplete.json" ]]
echo "Native Cargo inventory is stable with a warm build cache and rejects an incomplete build."
