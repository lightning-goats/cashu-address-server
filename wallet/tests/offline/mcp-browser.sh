#!/usr/bin/env bash
# Isolated two-profile integration. No service credentials, external URLs or
# real wallets. Run only in an unprivileged test namespace with loopback.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../../.."
# Preserve the virtualenv interpreter symlink and its installed packages.
python=$(realpath -s "${1:?disposable issuer interpreter}")
test -x "$python"
bin=$(realpath "${2:?PostgreSQL bin directory}")
cas=$(realpath "${3:?packaged CAS executable}")
: "${PYTHONPATH:?pass pinned issuer and fixture sources}"
if [[ -n ${CAS_TEST_PRINCIPAL:-} ]]; then
    [[ $CAS_TEST_PRINCIPAL == yes && -n ${CAS_TEST_MCP_EDGE:-} && -z ${CAS_TEST_DELIVERY:-} &&
          -z ${CAS_TEST_COUPLED_FD:-} ]]
fi
if [[ -n ${CAS_TEST_MCP_EDGE:-} ]]; then
    [[ $CAS_TEST_MCP_EDGE == yes || $CAS_TEST_MCP_EDGE == python ]]
    [[ $(id -u) != 0 && -x ${CAS_MCP_PYTHON:?} && -n ${CAS_MCP_BUNDLE:?} ]]
    "$python" -IB -c 'import socket; assert [name for _, name in socket.if_nameindex()] == ["lo"]'
    [[ "$(sha256sum < "$CAS_MCP_BUNDLE/SHA256SUMS")" == "a88fff1e8337538f9b94b2c4cec41593a807a2b374e84abffe4b2b556b0c62f8  -" ]]
    (cd "$CAS_MCP_BUNDLE" && sha256sum --check --strict --quiet SHA256SUMS)
fi
root=$(mktemp -d /tmp/cas-browser.XXXXXXXX)
cleanup() {
    if [[ -f "$root/recovered/postmaster.pid" ]]; then
        "$bin/pg_ctl" -D "$root/recovered" -m immediate -w stop >/dev/null 2>&1 || true
    fi
    "$bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT
unset PGHOST PGPORT PGUSER PGPASSWORD PGSERVICE PGDATABASE PGOPTIONS PGPASSFILE
"$bin/initdb" -D "$root/db" -U fixture --no-locale --encoding=UTF8 --auth-local=trust --auth-host=reject >"$root/init.log"
"$bin/pg_ctl" -D "$root/db" -l "$root/server.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
"$bin/psql" -Xq -h "$root" -U fixture -d postgres -f deploy/native/create-db.sql
CAS_DB_SOCKET="$root" CAS_DB_USER=cas_migrate CAS_DB_NAME=cashu_address "$cas" migrate
"$bin/psql" -Xq -h "$root" -U cas_migrate -d cashu_address -f deploy/native/roles.sql 2>"$root/roles.log"
mkdir "$root/creds"
openssl rand -out "$root/creds/route-key" 32
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 \
    -subj /CN=localhost -addext 'subjectAltName=IP:127.0.0.1,DNS:wallet-agent.example.invalid' \
    -keyout "$root/server.key" -out "$root/server.crt" 2>"$root/openssl.log"
CAS_TEST_PG_BIN="$bin" NODE_EXTRA_CA_CERTS="$root/server.crt" node wallet/agent/test-browser.mjs "$root" "$cas" "$python"
counts=$("$bin/psql" -XqAt -h "$root" -U cas_migrate -d cashu_address -c "
  SELECT (SELECT count(*) FROM address WHERE kind='free'),
         (SELECT count(*) FROM address WHERE guest_since IS NOT NULL),
         (SELECT count(*) FROM direct_cashu_consent),
         (SELECT count(*) FROM personal_payment), (SELECT count(*) FROM public_profile)")
[[ "$counts" == '2|1|2|0|0' ]]
echo 'PASS packaged PostgreSQL roles, two bindings and consents, zero invoice rows and zero profile writes'
