#!/usr/bin/env bash
set -euo pipefail

pg_bin=${1:?Pass the directory containing initdb and pg_ctl}
root=$(mktemp -d)
chmod 0700 "$root"
cleanup() {
    "$pg_bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

"$pg_bin/initdb" -D "$root/db" -U cas_test --no-locale --encoding=UTF8 --auth-local=trust >"$root/initdb.log"
"$pg_bin/pg_ctl" -D "$root/db" -l "$root/postgres.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
DATABASE_URL="postgresql://cas_test@localhost/postgres?host=$root" cargo test --locked --all-features
