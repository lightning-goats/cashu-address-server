#!/usr/bin/env bash
set -euo pipefail
root=${1:?Pass the disposable credential directory}
(
    cd "$root"
    umask 077
    for ca in ca wrong-ca; do
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
            -nodes -days 1 -subj "/CN=CAS fixture $ca" -keyout "$ca.key" -out "$ca.crt"
    done
    for name in server claimant edge recovery journal merchant; do
        openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
            -subj "/CN=cas-fixture-$name" -keyout "$name.key" -out "$name.csr"
        if [[ "$name" == server ]]; then
            printf '%s\n' 'subjectAltName=IP:127.0.0.1,DNS:addresses.example.com' 'extendedKeyUsage=serverAuth' > "$name.ext"
        else
            printf '%s\n' 'extendedKeyUsage=clientAuth' > "$name.ext"
        fi
        openssl x509 -req -in "$name.csr" -CA ca.crt -CAkey ca.key -CAcreateserial \
            -out "$name.crt" -days 1 -extfile "$name.ext"
        cat "$name.crt" "$name.key" > "$name.pem"
    done
    openssl rand -hex 24 > token
    openssl rand -hex 24 > recovery-token
    openssl rand -hex 24 > journal-token
    openssl rand -hex 24 > merchant-token
) 2>"$root/openssl.log"
