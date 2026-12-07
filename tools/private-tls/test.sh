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
    for ca in ca wrong-ca; do
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
            -nodes -days 1 -subj "/CN=CAS fixture $ca" -keyout "$ca.key" -out "$ca.crt"
    done
    for name in server claimant edge recovery; do
        openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
            -subj "/CN=cas-fixture-$name" -keyout "$name.key" -out "$name.csr"
        if [[ "$name" == server ]]; then
            printf '%s\n' 'subjectAltName=IP:127.0.0.1' 'extendedKeyUsage=serverAuth' > "$name.ext"
        else
            printf '%s\n' 'extendedKeyUsage=clientAuth' > "$name.ext"
        fi
        openssl x509 -req -in "$name.csr" -CA ca.crt -CAkey ca.key -CAcreateserial \
            -out "$name.crt" -days 1 -extfile "$name.ext"
        cat "$name.crt" "$name.key" > "$name.pem"
    done
    openssl rand -hex 24 > token
    openssl rand -hex 24 > recovery-token
) 2>"$root/openssl.log"
python3 "$here/fixture.py" "$root" &
pid=$!
for _ in {1..50}; do
    [[ -s "$root/port" ]] && break
    sleep 0.1
done
CAS_TEST_PRIVATE_TLS_DIR="$root" CAS_TEST_PRIVATE_TLS_ORIGIN="https://127.0.0.1:$(cat "$root/port")/" \
    cargo test --locked --test private_tls -- --ignored
