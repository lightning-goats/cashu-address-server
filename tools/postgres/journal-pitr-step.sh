#!/usr/bin/env bash
# Invoked only by the disposable test runner. This is not a production recovery command.
set -euo pipefail
action=${1:?checkpoint or restore}
owner=${2:?disposable PostgreSQL user}
root=$(realpath "${3:?disposable fixture root}")
pg_bin=$(realpath "${4:?PostgreSQL binaries}")
[[ -f "$root/.cas-pitr-fixture" && "$owner" == "$(id -un)" ]]
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
tool="$here/pitr.py"
primary=("$pg_bin/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root/primary-sock" -U "$owner" -d postgres)

archive_through() {
    local wal="$1"
    "${primary[@]}" -c 'SELECT pg_switch_wal()' >/dev/null
    for _ in {1..120}; do
        [[ -f "$root/offsite/wal/$wal" ]] && break
        sleep 0.25
    done
    [[ -f "$root/offsite/wal/$wal" ]]
}

case "$action" in
    checkpoint)
        [[ -S "$root/primary-sock/.s.PGSQL.5432" && ! -e "$root/disconnected-source" ]]
        python3 "$tool" base "$pg_bin" "$root/offsite" journal-base --host="$root/primary-sock" --user="$owner"
        wal=$("${primary[@]}" -c "SELECT pg_walfile_name(pg_create_restore_point('cas-enrollment-checkpoint'))")
        archive_through "$wal"
        ;;
    restore)
        [[ -S "$root/primary-sock/.s.PGSQL.5432" && ! -e "$root/disconnected-source" ]]
        [[ "$("${primary[@]}" -c 'SELECT count(*) FROM personal_issuance')" == 1 ]]
        wal=$("${primary[@]}" -c 'SELECT pg_walfile_name(pg_current_wal_insert_lsn())')
        archive_through "$wal"
        "$pg_bin/pg_ctl" -D "$root/primary" -m fast -w stop >/dev/null
        mv "$root/primary" "$root/disconnected-source"
        started=$SECONDS
        python3 "$tool" prepare "$pg_bin" "$root/offsite/journal-base" "$root/offsite/wal" \
            "$root/isolated/db" "$root/isolated/sock" cas-enrollment-checkpoint
        "$pg_bin/pg_ctl" -D "$root/isolated/db" -l "$root/replay.log" -w -t 20 start >/dev/null
        restored=("$pg_bin/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root/isolated/sock" -p 55432 -U "$owner" -d postgres)
        for _ in {1..50}; do
            [[ "$("${restored[@]}" -c 'SELECT pg_get_wal_replay_pause_state()')" == paused ]] && break
            sleep 0.1
        done
        [[ "$("${restored[@]}" -c 'SELECT pg_is_in_recovery(),pg_get_wal_replay_pause_state()')" == 't|paused' ]]
        [[ "$("${restored[@]}" -c 'SELECT count(*) FROM personal_payment')" == 0 ]]
        # Resume only this disposable isolated instance so the fixture can exercise reconciliation writes.
        [[ ! -e "$root/primary" && ! -S "$root/primary-sock/.s.PGSQL.5432" ]]
        "${restored[@]}" -c 'SELECT pg_wal_replay_resume()' >/dev/null
        for _ in {1..50}; do
            [[ "$("${restored[@]}" -c 'SELECT pg_is_in_recovery()')" == f ]] && break
            sleep 0.1
        done
        [[ "$("${restored[@]}" -c 'SELECT pg_is_in_recovery()')" == f ]]
        printf 'Disposable enrollment checkpoint restored and fenced in %ss.\n' "$((SECONDS - started))"
        ;;
    *) exit 2 ;;
esac
