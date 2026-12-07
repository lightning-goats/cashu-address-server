#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
root=$(mktemp -d /tmp/cas-org-test-XXXXXX)
cleanup() {
    for pid in "${nginx_pid:-}" "${receiver_pid:-}"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -rf -- "$root"
}
trap cleanup EXIT
domain=campaign.example.test
key=$(printf '%s' "$domain" | sha256sum | cut -c1-20)
socket="$root/cas-org-web-$key/http.sock"
mkdir -m 0700 -p "$root/certs/$domain" "$(dirname "$socket")"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 \
    -subj "/CN=$domain" -addext "subjectAltName=DNS:$domain" \
    -keyout "$root/certs/$domain/privkey.pem" -out "$root/certs/$domain/fullchain.pem" \
    2>"$root/openssl.log"
python3 - "$root/manifest.json" "$domain" <<'PY'
import json
from pathlib import Path
import sys
import time

Path(sys.argv[1]).write_text(json.dumps([{"domain": sys.argv[2], "verified_until_unix": int(time.time()) + 300}]))
PY
printf '[{"domain":"%s","verified_until_unix":0}]\n' "$domain" > "$root/expired.json"
renderer="$project/deploy/ingress/render-organization.py"
if "$renderer" "$root/expired.json" "$domain" > /dev/null 2>&1; then
    exit 1
fi
if "$renderer" "$root/manifest.json" "unverified.example.test" > /dev/null 2>&1; then
    exit 1
fi
port=$(python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    print(listener.getsockname()[1])
PY
)
"$renderer" "$root/manifest.json" "$domain" --certificate-root "$root/certs" --socket-root "$root" |
    sed "s/listen 443 ssl;/listen 127.0.0.1:$port ssl;/" > "$root/org.conf"
python3 - "$socket" <<'PY' &
import http.server
import json
import socketserver
import sys

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"path": self.path, "host": self.headers["Host"], "scheme": self.headers["X-Forwarded-Proto"]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass

with socketserver.UnixStreamServer(sys.argv[1], Handler) as receiver:
    receiver.serve_forever()
PY
receiver_pid=$!
cat > "$root/nginx.conf" <<NGINX
worker_processes 1;
pid $root/nginx.pid;
error_log $root/log;
events { worker_connections 64; }
http {
    client_body_temp_path $root/body;
    proxy_temp_path $root/proxy;
    include $project/deploy/ingress/http.conf;
    include $root/org.conf;
}
NGINX
nginx -t -p "$root" -c "$root/nginx.conf"
nginx -p "$root" -c "$root/nginx.conf" -g 'daemon off;' &
nginx_pid=$!
request=(curl --noproxy '*' -sS --cacert "$root/certs/$domain/fullchain.pem" --resolve "$domain:$port:127.0.0.1")
origin="https://$domain:$port"
callback='/lnurlp/alice/callback?amount=12000&nostr=%7b%22e%22%3a%22A%2Bb%2525%22%7d'
for _ in {1..50}; do
    if [[ -S "$socket" ]] && "${request[@]}" -f "$origin/.well-known/lnurlp/alice" >/dev/null 2>&1; then break; fi
    sleep 0.1
done
"${request[@]}" -f "$origin$callback" |
    jq -e --arg domain "$domain" --arg callback "$callback" '.path == $callback and .host == $domain and .scheme == "https"' > /dev/null
for path in /cas/recovery /cas/assets/recovery.mjs; do
    "${request[@]}" -f "$origin$path" |
        jq -e --arg path "$path" '.path == $path and .scheme == "https"' > /dev/null
done
[[ "$("${request[@]}" -I -o /dev/null -w '%{http_code}' "$origin$callback")" == 405 ]]
[[ "$("${request[@]}" -H 'Host: alternate.example.test' -o /dev/null -w '%{http_code}' "$origin$callback")" == 421 ]]
[[ "$("${request[@]}" -o /dev/null -w '%{http_code}' "$origin/api/v1/organization/begin")" == 404 ]]
for number in {11..19}; do
    [[ "$("${request[@]}" --interface "127.0.0.$number" -o /dev/null -w '%{http_code}' "$origin/lnurlp/limited/callback?amount=${number}000")" == 200 ]]
done
[[ "$("${request[@]}" --interface 127.0.0.20 -o /dev/null -w '%{http_code}' "$origin/lnurlp/limited/callback?amount=20000")" == 429 ]]
[[ "$("${request[@]}" --interface 127.0.0.20 -o /dev/null -w '%{http_code}' "$origin/lnurlp/another/callback?amount=20000")" == 200 ]]
echo 'Organization ingress checked certificate hostname, canonical authority, raw callbacks, control isolation, and destination limits.'
