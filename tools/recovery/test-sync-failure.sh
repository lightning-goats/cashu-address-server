#!/usr/bin/env bash
set -euo pipefail

binary=$(realpath -- "${1:?Pass the disposable CAS binary}")
root=$(mktemp -d)
pid=
traced=no
stop_receiver() {
    if [[ -n "$pid" ]]; then
        if [[ "$traced" == yes ]]; then
            kill -KILL "$pid" 2>/dev/null || true
        else
            kill "$pid" 2>/dev/null || true
        fi
        wait "$pid" 2>/dev/null || true
        pid=
    fi
}
cleanup() {
    stop_receiver
    rm -rf -- "$root"
}
trap cleanup EXIT
umask 077

mkdir -m 0700 "$root/credentials"
openssl rand -hex 24 > "$root/credentials/journal-token"
printf 'Authorization: Bearer %s\n' "$(cat "$root/credentials/journal-token")" > "$root/auth.header"
operation=00000000-0000-4000-8000-000000000001
printf '{"operation":"%s","key_id":"fixture","nonce":[0,0,0,0,0,0,0,0,0,0,0,0],"ciphertext":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17]}\n' \
    "$operation" > "$root/record.json"

start_receiver() {
    rm -f -- "$root/journal.sock"
    traced=no
    if [[ "$#" -gt 0 ]]; then
        traced=yes
    fi
    env -i PATH="$PATH" CREDENTIALS_DIRECTORY="$root/credentials" \
        CAS_RECOVERY_DIRECTORY="$records" CAS_JOURNAL_ENDPOINT="$root/journal.sock" \
        "$@" "$binary" journal > "$root/receiver.log" 2>&1 &
    pid=$!
    for _ in {1..50}; do
        [[ -S "$root/journal.sock" ]] && return
        kill -0 "$pid"
        sleep 0.1
    done
    cat "$root/receiver.log" >&2
    return 1
}

append_record() {
    curl --noproxy '*' --max-time 8 --unix-socket "$root/journal.sock" -sS \
        --request PUT -H "@$root/auth.header" -H 'Content-Type: application/json' \
        --data-binary "@$root/record.json" --output "$root/response.json" --write-out '%{http_code}' \
        "http://journal/private/cas/v1/recovery/$operation"
}

for sync_call in 1 2; do
    records="$root/records-$sync_call"
    mkdir -m 0700 "$records"
    target="$records/$operation.json"
    start_receiver strace -f --kill-on-exit -qq -y -e trace=fsync \
        -e "inject=fsync:error=ENOSPC:when=$sync_call" -o "$root/trace"
    [[ "$(append_record)" == 503 ]]
    [[ ! -s "$root/response.json" ]]
    stop_receiver
    if [[ "$sync_call" == 1 ]]; then
        grep -Eq 'fsync\([^)]*/records-1/\.[^)]*\.pending>\).*ENOSPC.*INJECTED' "$root/trace"
        [[ ! -e "$target" ]]
    else
        grep -Eq 'fsync\([^)]*/records-2>\).*ENOSPC.*INJECTED' "$root/trace"
        cp -- "$target" "$root/retained.json"
    fi
    [[ -z "$(find "$records" -name '*.pending' -print -quit)" ]]

    start_receiver
    [[ "$(append_record)" == 200 ]]
    jq -e --arg operation "$operation" \
        '.operation == $operation and (.digest | test("^[a-f0-9]{64}$"))' "$root/response.json" >/dev/null
    [[ "$(stat -c %a -- "$target")" == 600 ]]
    [[ "$(find "$records" -type f -name '*.json' | wc -l)" == 1 ]]
    if [[ "$sync_call" == 2 ]]; then
        cmp -- "$root/retained.json" "$target"
    fi
    stop_receiver
done

printf '%s\n' 'Journal file and directory fsync ENOSPC faults withheld acknowledgment and recovered the original append.'
