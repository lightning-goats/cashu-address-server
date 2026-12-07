#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root=$(mktemp -d)
cleanup() {
    if [[ -n "${pid:-}" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    fi
    rm -rf -- "$root"
}
trap cleanup EXIT
"$here/credentials.sh" "$root"
python3 "$here/fixture.py" "$root" &
pid=$!
for _ in {1..50}; do
    [[ -s "$root/port" ]] && break
    sleep 0.1
done
CAS_TEST_PRIVATE_TLS_DIR="$root" CAS_TEST_PRIVATE_TLS_ORIGIN="https://127.0.0.1:$(cat "$root/port")/" \
    cargo test --locked --test private_tls -- --ignored
