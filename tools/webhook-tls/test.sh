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
(
    cd "$root"
    umask 077
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
        -nodes -days 1 -subj '/CN=Fixture CA' -keyout ca.key -out ca.crt
    openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
        -nodes -subj '/CN=events.example.test' -keyout server.key -out server.csr
    printf '%s\n' 'subjectAltName=DNS:events.example.test' 'extendedKeyUsage=serverAuth' > server.ext
    openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial \
        -out server.crt -days 1 -extfile server.ext
) 2>"$root/openssl.log"
python3 "$here/fixture.py" "$root" &
pid=$!
for _ in {1..50}; do
    [[ -s "$root/port" ]] && break
    sleep 0.1
done
CAS_WEBHOOK_TLS_CA="$root/ca.crt" CAS_WEBHOOK_TLS_PORT="$(cat "$root/port")" \
    cargo test --locked --lib webhook::tests::posts_only_to_the_pinned_https_host_and_does_not_redirect -- --ignored
