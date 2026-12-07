#!/usr/bin/env bash
set -euo pipefail
: "${CAS_DB_SOCKET:?Disposable PostgreSQL socket directory is required}"
: "${CAS_DB_USER:?Disposable PostgreSQL owner is required}"
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
python3 "$project/deploy/ingress/render.py" "$here/manifest.json" "$root"
psql_args=(-h "$CAS_DB_SOCKET" -U "$CAS_DB_USER" -d "$CAS_DB_NAME" -v ON_ERROR_STOP=1)
psql "${psql_args[@]}" -f "$root/reserve-legacy.sql" >/dev/null
psql "${psql_args[@]}" -f "$root/reserve-legacy.sql" >/dev/null
[[ "$(psql "${psql_args[@]}" -Atc "SELECT count(*) FROM address WHERE kind='reserved' AND domain='addresses.example.com'")" == 2 ]]
psql "${psql_args[@]}" <<'SQL' >/dev/null
INSERT INTO account (pubkey) VALUES (decode(repeat('11',32),'hex'));
INSERT INTO address(domain,name,owner,kind) VALUES ('addresses.example.com','new-collision',decode(repeat('11',32),'hex'),'free');
SQL
jq '.lightning_names += ["new-collision","must-rollback"]' "$here/manifest.json" > "$root/collision.json"
python3 "$project/deploy/ingress/render.py" "$root/collision.json" "$root/conflict"
if psql "${psql_args[@]}" -f "$root/conflict/reserve-legacy.sql" >"$root/conflict.log" 2>&1; then
    exit 1
fi
grep -Fq 'CAS address conflicts with reviewed legacy manifest' "$root/conflict.log"
[[ "$(psql "${psql_args[@]}" -Atc "SELECT count(*) FROM address WHERE name='must-rollback'")" == 0 ]]
echo 'Legacy SQL reserved allocatable names, preserved existing rows and rejected a collision atomically.'
