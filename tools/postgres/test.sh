#!/usr/bin/env bash
set -euo pipefail

pg_bin=${1:?Pass the directory containing initdb and pg_ctl}
root=$(mktemp -d)
chmod 0700 "$root"
cleanup() {
    if [[ -n "${server_pid:-}" ]]; then
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
    fi
    "$pg_bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

"$pg_bin/initdb" -D "$root/db" -U cas_test --no-locale --encoding=UTF8 --auth-local=trust >"$root/initdb.log"
"$pg_bin/pg_ctl" -D "$root/db" -l "$root/postgres.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
"$pg_bin/psql" -X -q -h "$root" -U cas_test -d postgres -f deploy/native/create-db.sql
CAS_TEST_PG_BIN="$pg_bin" DATABASE_URL="postgresql://cas_test@localhost/postgres?host=$root" \
    cargo test --locked --all-features

cargo build --locked
target_dir=$(cargo metadata --no-deps --locked --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
binary="$target_dir/debug/cashu-address-server"
export CAS_DB_SOCKET="$root" CAS_DB_USER=cas_test CAS_DB_NAME=postgres
"$binary" migrate

mkdir -m 0700 "$root/api" "$root/creds"
dd if=/dev/urandom of="$root/creds/route-key" bs=32 count=1 status=none
chmod 0600 "$root/creds/route-key"

test_socket() {
    local socket="$root/api/$1.sock"
    CAS_EDGE_ENDPOINT="$socket" CAS_ENROLLMENT_ENABLED="$1" \
        CREDENTIALS_DIRECTORY="$root/creds" CAS_ROUTE_KEY_ID=fixture \
        CAS_ORIGIN=https://addresses.example.com CAS_MINT_URL=https://mint.example.com \
        CAS_APPROVED_RELAYS=wss://relay.example.com "$binary" serve &
    server_pid=$!
    for _ in {1..50}; do
        [[ -S "$socket" && "$(stat -c %a -- "$socket")" == 660 ]] && break
        sleep 0.1
    done
    [[ -S "$socket" && "$(stat -c %a -- "$socket")" == 660 ]]
    [[ "$(curl --noproxy '*' --unix-socket "$socket" -sS -o /dev/null -w '%{http_code}' http://cas/healthz)" == 204 ]]
    [[ "$(curl --noproxy '*' --unix-socket "$socket" -sS -o /dev/null -w '%{http_code}' http://cas/api/v1/membership/catalog)" == 404 ]]
    [[ "$(curl --noproxy '*' --unix-socket "$socket" -sS -X POST -o "$root/challenge.json" -w '%{http_code}' http://cas/api/v1/account/challenge)" == "$2" ]]
    kill "$server_pid"
    wait "$server_pid" || true
    server_pid=
}
test_socket no 404
test_socket yes 200
python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["sign_url"].startswith("https://addresses.example.com/api/v1/account/route?challenge=")' "$root/challenge.json"

mkdir -m 0700 "$root/recovery"
openssl rand -hex 24 > "$root/creds/journal-token"
chmod 0600 "$root/creds/journal-token"
socket="$root/api/journal.sock"
CREDENTIALS_DIRECTORY="$root/creds" CAS_RECOVERY_DIRECTORY="$root/recovery" \
    CAS_JOURNAL_ENDPOINT="$socket" "$binary" journal &
server_pid=$!
for _ in {1..50}; do
    [[ -S "$socket" && "$(stat -c %a -- "$socket")" == 660 ]] && break
    sleep 0.1
done
[[ -S "$socket" && "$(stat -c %a -- "$socket")" == 660 ]]
(
    umask 077
    printf 'Authorization: Bearer %s\n' "$(cat "$root/creds/journal-token")" > "$root/journal.header"
)
ready_url=http://journal/private/cas/v1/recovery/ready
[[ "$(curl --noproxy '*' --unix-socket "$socket" -sS -o /dev/null -w '%{http_code}' "$ready_url")" == 401 ]]
[[ "$(curl --noproxy '*' --unix-socket "$socket" -fsS -H "@$root/journal.header" "$ready_url")" == '{"directory_ready":true}' ]]
[[ -z "$(ls -A "$root/recovery")" ]]
chmod 0500 "$root/recovery"
[[ "$(curl --noproxy '*' --unix-socket "$socket" -sS -H "@$root/journal.header" -o /dev/null -w '%{http_code}' "$ready_url")" == 503 ]]
chmod 0700 "$root/recovery"
operation=$(python3 -c 'import uuid; print(uuid.uuid4())')
python3 -c 'import json,sys; print(json.dumps(dict(operation=sys.argv[1],key_id="fixture",nonce=[3]*12,ciphertext=[7]*32)))' \
    "$operation" > "$root/journal.json"
curl --noproxy '*' --unix-socket "$socket" -fsS --request PUT \
    -H "@$root/journal.header" -H 'Content-Type: application/json' --data-binary "@$root/journal.json" \
    "http://journal/private/cas/v1/recovery/$operation" > "$root/journal.ack"
[[ "$(stat -c %a -- "$root/recovery/$operation.json")" == 600 ]]
python3 -c 'import json,sys; ack=json.load(open(sys.argv[1])); assert ack["operation"]==sys.argv[2] and len(bytes.fromhex(ack["digest"]))==32' \
    "$root/journal.ack" "$operation"
kill "$server_pid"
wait "$server_pid" || true
server_pid=

tools/ingress/test-reservations.sh
tools/ingress/test-roles.sh "$binary"

(
    umask 077
    openssl rand 32 > "$root/creds/payment-key"
    openssl rand 32 > "$root/creds/delivery-handoff-key"
    openssl rand 32 > "$root/creds/receipt-handoff-key"
)
CAS_DB_USER=cas_claimant CREDENTIALS_DIRECTORY="$root/creds" CAS_ROUTE_KEY_ID=fixture \
    CAS_PAYMENT_KEY_ID=fixture CAS_ORIGIN=https://addresses.example.com \
    CAS_MINT_URL=https://mint.example.com CAS_APPROVED_RELAYS=wss://relay.example.com \
    "$binary" receipt-key-status 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 \
    | python3 -c '
import json
import sys

assert json.load(sys.stdin) == {"pending_quotes":0, "unpaid_current":0, "unpaid_expired":0,
    "paid_unfinished":0, "unknown_signer":0, "conflicting_handoff":0,
    "unreadable_handoff":0, "safe_to_retire":True}
'
