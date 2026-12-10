#!/usr/bin/env bash
set -euo pipefail

pg_bin=${1:?Pass the directory containing initdb and pg_ctl}
: "${CAS_PLAYWRIGHT_MODULE:?Set the path to the Playwright module}"
: "${CAS_NOSTR_BUNDLE:?Set the path to the pinned Goats Nostr browser bundle}"
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
root=$(mktemp -d)
chmod 0700 "$root"
cleanup() {
    for pid in "${nginx_pid:-}" "${edge_pid:-}" "${inbox_pid:-}"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    "$pg_bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

cd "$project"
cargo build --locked
target=$(cargo metadata --locked --no-deps --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
binary="$target/debug/cashu-address-server"

"$pg_bin/initdb" -D "$root/db" -U cas_test --no-locale --encoding=UTF8 --auth-local=trust > "$root/initdb.log"
"$pg_bin/pg_ctl" -D "$root/db" -l "$root/postgres.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null

read -r port wallet_port other_port landing_port < <(python3 - <<'PY'
import socket
from contextlib import ExitStack
with ExitStack() as stack:
    listeners = [stack.enter_context(socket.socket()) for _ in range(4)]
    for listener in listeners:
        listener.bind(("127.0.0.1", 0))
    print(*(listener.getsockname()[1] for listener in listeners))
PY
)
mkdir -m 0700 "$root/sockets" "$root/credentials"
for key in route-key delivery-handoff-key; do
    openssl rand 32 > "$root/credentials/$key"
    chmod 0600 "$root/credentials/$key"
done
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 \
    -subj /CN=localhost -addext subjectAltName=DNS:localhost \
    -keyout "$root/tls.key" -out "$root/tls.crt" 2>"$root/openssl.log"
cp "$here/legacy.json" "$root/legacy.json"
export CAS_DB_SOCKET="$root" CAS_DB_USER=cas_test CAS_DB_NAME=postgres \
    CREDENTIALS_DIRECTORY="$root/credentials" CAS_ROUTE_KEY_ID=fixture \
    CAS_MINT_URL=https://mint.example.com CAS_APPROVED_RELAYS=wss://relay.example.com \
    CAS_ORIGIN="https://localhost:$port" CAS_EDGE_ENDPOINT="$root/sockets/web.sock" \
    CAS_INBOX_ENDPOINT="$root/sockets/inbox.sock"
if [[ "${CAS_TEST_WALLET_BROWSER:-no}" == yes ]]; then
    export CAS_WALLET_API_ORIGIN="https://localhost:$wallet_port" CAS_TEST_OTHER_ORIGIN="https://localhost:$other_port"
    export CAS_BROWSER_LANDING_ORIGIN="https://localhost:$landing_port"
fi
"$binary" migrate
psql -h "$root" -U cas_test -d postgres -v ON_ERROR_STOP=1 -f "$project/deploy/native/create-db.sql" >/dev/null
psql -h "$root" -U cas_test -d postgres -f "$project/deploy/native/roles.sql" >/dev/null 2>&1
CAS_DB_USER=cas_inbox "$binary" inbox &
inbox_pid=$!
CAS_DB_USER=cas_web CAS_ENROLLMENT_ENABLED=yes CAS_PUBLIC_PAGES_ENABLED=yes CAS_LEGACY_NIP05_FILE="$root/legacy.json" \
    CAS_INBOX_UPSTREAM="$CAS_INBOX_ENDPOINT" CAS_MEMBERSHIP_UPSTREAM="$root/sockets/membership.sock" \
    CAS_ORGANIZATION_UPSTREAM="$root/sockets/organization.sock" "$binary" serve &
edge_pid=$!

cat > "$root/nginx.conf" <<NGINX
worker_processes 1;
error_log $root/nginx.log notice;
pid $root/nginx.pid;
events { worker_connections 64; }
http {
    access_log off;
    client_body_temp_path $root/body;
    proxy_temp_path $root/proxy;
    fastcgi_temp_path $root/fastcgi;
    uwsgi_temp_path $root/uwsgi;
    scgi_temp_path $root/scgi;
    upstream cas_fixture { server unix:$CAS_EDGE_ENDPOINT; }
    server {
        listen 127.0.0.1:$port ssl;
        server_name localhost;
        ssl_certificate $root/tls.crt;
        ssl_certificate_key $root/tls.key;
        location / { proxy_pass http://cas_fixture; proxy_next_upstream off; }
    }
    server {
        listen 127.0.0.1:$wallet_port ssl;
        listen 127.0.0.1:$other_port ssl;
        server_name localhost;
        ssl_certificate $root/tls.crt;
        ssl_certificate_key $root/tls.key;
        default_type text/html;
        return 200 '<!doctype html><title>Disposable browser origin</title>';
    }
    server {
        listen 127.0.0.1:$landing_port ssl;
        server_name localhost;
        ssl_certificate $root/tls.crt;
        ssl_certificate_key $root/tls.key;
        location = / { proxy_pass http://cas_fixture/cas; }
        location /cas/assets/ { proxy_pass http://cas_fixture; }
        location = /cas/setup { return 302 $CAS_ORIGIN/cas/setup; }
        location = /cas/inbox { return 302 $CAS_ORIGIN/cas/inbox; }
        location / { return 404; }
    }
}
NGINX
nginx -p "$root" -c "$root/nginx.conf" -g 'daemon off;' &
nginx_pid=$!
for _ in {1..50}; do
    if curl --noproxy '*' --silent --fail --cacert "$root/tls.crt" "$CAS_ORIGIN/healthz" >/dev/null; then break; fi
    sleep 0.1
done
curl --noproxy '*' --silent --fail --cacert "$root/tls.crt" "$CAS_ORIGIN/healthz" >/dev/null
node "$here/test.cjs" "$project/tests/fixtures/android-locked.txt"
