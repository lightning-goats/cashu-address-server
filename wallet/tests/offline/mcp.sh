#!/usr/bin/env bash
# Run in an isolated network with loopback only. Both TLS endpoints and all
# credentials are disposable and confidential even in this rehearsal.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
: "${PYTHONPATH:?provide the pinned disposable issuer and test paths}"
test -x "${1:?pass the disposable issuer interpreter}"
mode=--mcp
if [[ $# != 1 ]]; then
    [[ $# == 2 && ( $2 == --shared || $2 == --send-first ) ]] || exit 2
    mode=--mcp-${2#--}
fi
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 \
    -subj /CN=localhost -addext 'subjectAltName=IP:127.0.0.1' \
    -keyout "$dir/server.key" -out "$dir/server.crt" 2>"$dir/openssl.log"
NODE_EXTRA_CA_CERTS="$dir/server.crt" CAS_FIXTURE_TLS="$dir" node direct.mjs "$1" "$mode"
