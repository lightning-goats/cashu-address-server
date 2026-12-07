#!/usr/bin/env bash
set -euo pipefail
pg_bin=$(realpath "${1:?Pass the directory containing PostgreSQL binaries}")
mode=${2:-}
[[ -z "$mode" || "$mode" == --journal ]]
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd "$here/../.."
umask 077
root=$(mktemp -d)
touch "$root/.cas-pitr-fixture"
cleanup() {
    "$pg_bin/pg_ctl" -D "$root/isolated/db" -m immediate -w stop >/dev/null 2>&1 || true
    "$pg_bin/pg_ctl" -D "$root/primary" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT
mkdir "$root/primary-sock" "$root/isolated" "$root/isolated/sock" "$root/offsite" "$root/offsite/wal"
tool="$here/pitr.py"
owner=$(id -un)
started=$SECONDS
"$pg_bin/initdb" -D "$root/primary" --no-locale --encoding=UTF8 --auth-local=peer --auth-host=reject >"$root/initdb.log"
python3 - "$root" "$tool" <<'PY'
from pathlib import Path
import shlex
import sys

root, tool = sys.argv[1:]
archive = shlex.join([sys.executable, tool, "archive", root + "/offsite/wal"]) + " '%p' '%f'"
def quote(value):
    return "'" + value.replace("\\", "\\\\").replace("'", "''") + "'"
with open(Path(root) / "primary/postgresql.conf", "a") as config:
    config.write("\nlisten_addresses=''\narchive_mode=on\nwal_level=replica\n")
    config.write("unix_socket_directories=" + quote(root + "/primary-sock") + "\n")
    config.write("archive_command=" + quote(archive) + "\n")
PY
"$pg_bin/pg_ctl" -D "$root/primary" -l "$root/primary.log" -w start >/dev/null
if [[ "$mode" == --journal ]]; then
    CAS_TEST_PITR_ROOT="$root" CAS_TEST_PITR_PG_BIN="$pg_bin" CAS_TEST_PITR_USER="$owner" \
        cargo test --locked --test enrollment claimant_reconciles_physical_restore -- --ignored --exact --nocapture
    exit
fi
cargo build --locked
target_dir=$(cargo metadata --no-deps --locked --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
CAS_DB_SOCKET="$root/primary-sock" CAS_DB_USER="$owner" CAS_DB_NAME=postgres "$target_dir/debug/cashu-address-server" migrate
primary=("$pg_bin/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root/primary-sock" -U "$owner" -d postgres)
"${primary[@]}" <<'SQL'
INSERT INTO account(pubkey) VALUES (decode(repeat('11',32),'hex'));
INSERT INTO address(domain,name,owner,kind) VALUES ('addresses.example.com','fixture',decode(repeat('11',32),'hex'),'free');
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
 VALUES (decode(repeat('11',32),'hex'),'addresses.example.com',1,'fixture',decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'));
SQL
python3 "$tool" base "$pg_bin" "$root/offsite" fixture-base --host="$root/primary-sock" --user="$owner"
"${primary[@]}" <<'SQL'
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
 VALUES (decode(repeat('11',32),'hex'),'addresses.example.com',2,'fixture',decode(repeat('22',12),'hex'),decode(repeat('22',32),'hex'));
BEGIN;
INSERT INTO personal_payment (operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,redemption_fee,
    description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,journal_confirmed_at,
    quote_id, invoice, payment_hash, invoice_expires_at, paid_at)
 VALUES ('00000000-0000-4000-8000-000000000001','addresses.example.com','fixture',decode(repeat('11',32),'hex'),2,
    'https://mint.example.com',9000,'0011223344556677',1,decode(repeat('11',32),'hex'),'fixture',
    decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'),decode(repeat('11',32),'hex'),now(),
    'fixture-quote','synthetic-invoice',decode(repeat('12',32),'hex'),9999999999,now());
INSERT INTO personal_payment_job(operation,kind) VALUES ('00000000-0000-4000-8000-000000000001','issue');
COMMIT;
SELECT pg_create_restore_point('cas-before-issuance');
INSERT INTO personal_issuance(operation,key_id,nonce,encrypted_proofs)
 VALUES ('00000000-0000-4000-8000-000000000001','fixture',decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'));
UPDATE personal_payment_job SET finished_at=now() WHERE kind='issue';
SQL
wal=$("${primary[@]}" -c 'SELECT pg_walfile_name(pg_current_wal_insert_lsn())')
"${primary[@]}" -c 'SELECT pg_switch_wal()' >/dev/null
for _ in {1..120}; do
    [[ -f "$root/offsite/wal/$wal" ]] && break
    sleep 0.25
done
[[ -f "$root/offsite/wal/$wal" ]]
python3 "$tool" archive "$root/offsite/wal" "$root/offsite/wal/$wal" "$wal"
printf 'different contents' > "$root/conflict"
if python3 "$tool" archive "$root/offsite/wal" "$root/conflict" "$wal" 2>"$root/archive-conflict.log"; then
    echo 'an existing archive segment was replaced' >&2
    exit 1
fi
"$pg_bin/pg_ctl" -D "$root/primary" -m fast -w stop >/dev/null
mv "$root/primary" "$root/disconnected-source"
cp -a "$root/offsite/fixture-base" "$root/offsite/damaged-base"
printf 'damage' >> "$root/offsite/damaged-base/PG_VERSION"
if python3 "$tool" prepare "$pg_bin" "$root/offsite/damaged-base" "$root/offsite/wal" \
    "$root/isolated/refused" "$root/isolated/sock" cas-before-issuance >"$root/damaged.log" 2>&1; then
    echo 'a damaged base backup passed verification' >&2
    exit 1
fi
[[ ! -e "$root/isolated/refused" ]]
restore_started=$SECONDS
python3 "$tool" prepare "$pg_bin" "$root/offsite/fixture-base" "$root/offsite/wal" \
    "$root/isolated/db" "$root/isolated/sock" cas-before-issuance
if python3 "$tool" prepare "$pg_bin" "$root/offsite/fixture-base" "$root/offsite/wal" \
    "$root/isolated/db" "$root/isolated/sock" cas-before-issuance >"$root/existing.log" 2>&1; then
    echo 'an existing recovery destination was reused' >&2
    exit 1
fi
"$pg_bin/pg_ctl" -D "$root/isolated/db" -l "$root/replay.log" -w -t 20 start >/dev/null
restored=("$pg_bin/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root/isolated/sock" -p 55432 -U "$owner" -d postgres)
for _ in {1..50}; do
    [[ "$("${restored[@]}" -c 'SELECT pg_get_wal_replay_pause_state()')" == paused ]] && break
    sleep 0.1
done
[[ "$("${restored[@]}" -c 'SELECT pg_is_in_recovery(),pg_get_wal_replay_pause_state()')" == 't|paused' ]]
[[ "$("${restored[@]}" -c 'SELECT max(version) FROM wallet_route')" == 2 ]]
[[ "$("${restored[@]}" -c 'SELECT count(*),sum(amount_msat) FROM personal_payment WHERE paid_at IS NOT NULL AND route_version=2')" == '1|9000' ]]
[[ "$("${restored[@]}" -c "SELECT count(*) FROM personal_payment_job WHERE kind='issue' AND finished_at IS NULL")" == 1 ]]
[[ "$("${restored[@]}" -c 'SELECT count(*) FROM personal_issuance')" == 0 ]]
if "${restored[@]}" -c 'UPDATE account SET suspended_at=now()' >"$root/write.out" 2>"$root/write.err"; then
    echo 'the recovery target accepted a write' >&2
    exit 1
fi
grep -F 'read-only transaction' "$root/write.err" >/dev/null
printf 'PITR reached the named recovery point: one paid 9-sat quote on route v2, one pending job, zero issued rows. Writes refused. Restore %ss, whole fixture %ss.\n' "$((SECONDS - restore_started))" "$((SECONDS - started))"
