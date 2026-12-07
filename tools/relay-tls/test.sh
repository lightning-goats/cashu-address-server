#!/usr/bin/env bash
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
(
    cd "$root"
    umask 077
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
        -nodes -days 1 -subj '/CN=Disposable relay CA' -keyout ca.key -out ca.crt
    for host in relay.fixture.test wrong.fixture.test; do
        openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
            -nodes -subj "/CN=$host" -keyout "$host.key" -out "$host.csr"
        printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\n' "$host" > "$host.ext"
        openssl x509 -req -in "$host.csr" -CA ca.crt -CAkey ca.key -CAcreateserial \
            -out "$host.crt" -days 1 -extfile "$host.ext"
    done
) 2>"$root/openssl.log"
CAS_TEST_RELAY_TLS_DIR="$root" \
    cargo test --locked --lib relay::relay_tls_tests::retries_after_relay_tls_failure_and_delivers_a_signed_gift -- --ignored
