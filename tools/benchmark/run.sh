#!/usr/bin/env bash
set -euo pipefail
pg_bin=${1:?Pass the PostgreSQL bin directory}
out=$(realpath -m "${2:?Pass a new report directory}")
mkdir -- "$out"
root=$(mktemp -d /tmp/cas-capacity-XXXXXX)
chmod 0700 "$root"
cleanup() {
    "$pg_bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

# All builds precede the measured observation window.
cargo build --release --locked --bin cashu-address-server --example capacity_fixture
target=$(cargo metadata --locked --no-deps --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
"$pg_bin/initdb" -D "$root/db" -U cas_test --no-locale --encoding=UTF8 --auth-local=trust >"$root/initdb.log"
"$pg_bin/pg_ctl" -D "$root/db" -l "$root/postgres.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
mkdir -m 0700 "$root/recovery"
CAS_DB_SOCKET="$root" CAS_DB_USER=cas_test CAS_DB_NAME=postgres "$target/release/cashu-address-server" migrate
export CAS_CAPACITY_DATABASE="postgresql://cas_test@localhost/postgres?host=$root"
export CAS_CAPACITY_JOURNAL="$root/recovery"
psql=("$pg_bin/psql" -h "$root" -U cas_test -d postgres -v ON_ERROR_STOP=1)
snapshot() {
    "${psql[@]}" -Atc "SELECT json_build_object(
      'database_bytes', pg_database_size(current_database()),
      'wal_position_bytes', pg_wal_lsn_diff(pg_current_wal_insert_lsn(),'0/0'::pg_lsn))"
}
snapshot > "$root/before.json"
python3 tools/benchmark/sample.py "$target/release/examples/capacity_fixture" \
    "$root/db/postmaster.pid" "$root/phases.txt" "$root/workload.json"
snapshot > "$root/after.json"

start=$(date +%s%N)
"$pg_bin/pg_dump" -h "$root" -U cas_test -d postgres --format=custom \
    --exclude-table-data=public.guest_automatic_permission --file="$root/fixture.dump"
python3 -c 'import os,sys; f=open(sys.argv[1],"rb"); os.fsync(f.fileno())' "$root/fixture.dump"
backup_ns=$(( $(date +%s%N) - start ))
"${psql[@]}" -c 'CREATE DATABASE cas_restore_fixture' >/dev/null
start=$(date +%s%N)
"$pg_bin/pg_restore" -h "$root" -U cas_test -d cas_restore_fixture --exit-on-error "$root/fixture.dump"
restore_ns=$(( $(date +%s%N) - start ))
original=$("${psql[@]}" -Atc 'SELECT count(*) FROM personal_issuance')
restored=$("$pg_bin/psql" -h "$root" -U cas_test -d cas_restore_fixture -Atc 'SELECT count(*) FROM personal_issuance')
[[ "$original" == "$restored" ]]
[[ $("$pg_bin/psql" -h "$root" -U cas_test -d cas_restore_fixture -Atc \
     'SELECT count(*) FROM guest_automatic_permission') == 0 ]]
revision=$(git rev-parse HEAD)
dirty=false
if [[ -n "$(git status --porcelain)" ]]; then dirty=true; fi

python3 - "$root" "$out" "$backup_ns" "$restore_ns" "$revision" "$dirty" "$(findmnt -T "$root" -n -o FSTYPE)" <<'PY'
import json
from pathlib import Path
import sys

root, out = map(Path, sys.argv[1:3])
backup_ns, restore_ns, revision, dirty, filesystem = sys.argv[3:]
report = json.loads((root / "workload.json").read_text())
before = json.loads((root / "before.json").read_text())
after = json.loads((root / "after.json").read_text())
report["revision"] = revision
report["worktree_dirty"] = dirty == "true"
report["host_class"]["fixture_filesystem"] = filesystem
report["storage"] = {
    "database_before_bytes": before["database_bytes"],
    "database_after_bytes": after["database_bytes"],
    "wal_generated_bytes": after["wal_position_bytes"] - before["wal_position_bytes"],
    "encrypted_journal_file_bytes": sum(file.stat().st_size for file in (root / "recovery").glob("*.json")),
    "backup_archive_bytes": (root / "fixture.dump").stat().st_size,
    "backup_seconds": int(backup_ns) / 1e9,
    "restore_seconds": int(restore_ns) / 1e9,
    "backup_restore_issuance_rows_match": True,
}
report["storage"]["approximate_bytes_per_enrollment"] = (
    report["enrollment"]["database_growth_bytes"] / report["enrollment"]["count"]
)
report["storage"]["approximate_database_bytes_per_payment"] = max(
    0, after["database_bytes"] - before["database_bytes"] - report["enrollment"]["database_growth_bytes"]
) / report["successful_payments"]
report["storage"]["journal_bytes_per_payment"] = (
    report["storage"]["encrypted_journal_file_bytes"] / report["successful_payments"]
)
(out / "application.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
PY
echo "$out/application.json"
