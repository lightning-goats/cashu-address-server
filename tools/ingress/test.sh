#!/usr/bin/env bash
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
root=$(mktemp -d)
cleanup() {
    for pid in "${nginx_pid:-}" "${cas_pid:-}" "${legacy_pid:-}"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -rf -- "$root"
}
trap cleanup EXIT
python3 "$project/deploy/ingress/render.py" "$here/manifest.json" "$root/rendered"
python3 "$here/fixture.py" "$root/legacy.sock" legacy &
legacy_pid=$!
python3 "$here/fixture.py" "$root/edge.sock" cas &
cas_pid=$!
port=$(python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    print(listener.getsockname()[1])
PY
)
cat > "$root/nginx.conf" <<NGINX
worker_processes 1;
error_log $root/nginx.log notice;
pid $root/nginx.pid;
events { worker_connections 64; }
http {
    access_log $root/access.log;
    client_body_temp_path $root/body;
    proxy_temp_path $root/proxy;
    fastcgi_temp_path $root/fastcgi;
    uwsgi_temp_path $root/uwsgi;
    scgi_temp_path $root/scgi;
    include $root/rendered/legacy-map.conf;
    include $project/deploy/ingress/http.conf;
    upstream cas_edge_origin { server unix:$root/edge.sock; }
    upstream cas_legacy_origin { server unix:$root/legacy.sock; }
    server {
        listen 127.0.0.1:$port;
        server_name addresses.example.com;
        include $project/deploy/ingress/server.conf;
        location = /untouched { return 200 "site"; }
        location = /browser-cors.html { root $root; }
    }
    server {
        listen 127.0.0.1:$port;
        server_name other.example.test;
        include $project/deploy/ingress/server.conf;
    }
}
NGINX
nginx -t -p "$root" -c "$root/nginx.conf"
nginx -p "$root" -c "$root/nginx.conf" -g 'daemon off;' &
nginx_pid=$!
base="http://127.0.0.1:$port"
for _ in {1..50}; do
    if curl --noproxy '*' -fsS "$base/untouched" > /dev/null 2>&1 && [[ -S "$root/legacy.sock" && -S "$root/edge.sock" ]]; then
        break
    fi
    sleep .1
done

check() {
    local path="$1" role="$2"
    curl --noproxy '*' -fsS "$base$path" | jq -e --arg role "$role" --arg path "$path" '.role == $role and .path == $path' >/dev/null
}
check '/.well-known/lnurlp/fixture-herd' legacy
check '/lnurlp/fixture-member.old/callback?amount=5000&nostr=%7b%22e%22%3a%22A%2Bb%2525%22%7d' legacy
check '/.well-known/lnurlp/unknown-cas-name' cas
check '/lnurlp/new-name/callback?amount=6000&nostr=%7b%22e%22%3a%22A%2Bb%2525%22%7d' cas
check '/.well-known/nostr.json?name=fixture-identity' cas
check '/@new-name' cas
check '/cas/recovery' cas
check '/cas/assets/recovery.mjs' cas
[[ "$(curl --noproxy '*' -sSI -o /dev/null -w '%{http_code}' "$base/lnurlp/new-name/callback?amount=6000&nostr=sentinel")" == 405 ]]
[[ "$(curl --noproxy '*' -fsS "$base/untouched")" == site ]]

status() {
    curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' "$@"
}
cors_header() {
    curl --noproxy '*' -sS -D - -o /dev/null -H 'Origin: http://localhost' "$@" |
        tr -d '\r' | awk 'tolower($1) == "access-control-allow-origin:" {print $2}'
}
[[ "$(cors_header "$base/.well-known/lnurlp/public-name")" == '*' ]]
[[ "$(cors_header -I "$base/lnurlp/public-name/callback")" == '*' ]]
[[ -z "$(cors_header -X POST "$base/api/v1/inbox/challenge")" ]]
[[ -z "$(cors_header -X POST "$base/api/v1/account/challenge")" ]]
[[ -z "$(cors_header "$base/.well-known/lnurlp/fixture-herd")" ]]

if [[ -n "${CAS_CHROMIUM:-}" ]]; then
    cat > "$root/browser-cors.html" <<'HTML'
<!doctype html><title>LNURL CORS</title><body>waiting
<script>
(async () => {
    const origin = new URL(location.href);
    origin.hostname = "127.0.0.1";
    const get = (path, options) => fetch(new URL(path, origin), {credentials: "omit", ...options});
    try {
        const discovery = await (await get("/.well-known/lnurlp/browser-cas")).json();
        const zap = "/lnurlp/browser-cas/callback?amount=15000&nostr=%7B%22kind%22%3A9734%7D";
        const invoice = await (await get(zap)).json();
        const denied = await get(zap, {method: "HEAD"});
        if (discovery.role !== "cas" || invoice.path !== zap || denied.status !== 405) {
            throw new Error("unexpected public responses");
        }
        for (const path of ["/api/v1/account/challenge", "/api/v1/inbox/challenge"]) {
            const readable = await get(path, {method: "POST"}).then(() => true, () => false);
            if (readable) throw new Error("private API readable from another origin");
        }
        document.body.textContent = "LNURL CORS passed";
    } catch (error) {
        document.body.textContent = String(error);
    }
})();
</script>
HTML
    timeout 20s "$CAS_CHROMIUM" --headless --no-sandbox --disable-gpu \
        --user-data-dir="$root/chromium" --virtual-time-budget=10000 --dump-dom \
        "http://localhost:$port/browser-cors.html" > "$root/browser-result.html" 2> "$root/chromium.log"
    rg -q '<body>LNURL CORS passed</body>' "$root/browser-result.html"
fi
for number in {11..19}; do
    [[ "$(status --interface "127.0.0.$number" "$base/lnurlp/limited/callback?amount=${number}000")" == 200 ]]
done
[[ "$(status --interface 127.0.0.20 "$base/lnurlp/lim%69ted/callback?amount=20000&nostr=sentinel")" == 429 ]]
[[ "$(cors_header --interface 127.0.0.20 "$base/lnurlp/lim%69ted/callback?amount=20000&nostr=sentinel")" == '*' ]]
[[ "$(status --interface 127.0.0.20 "$base/lnurlp/another/callback?amount=20000")" == 200 ]]
[[ "$(status --interface 127.0.0.20 -H 'Host: other.example.test' "$base/lnurlp/limited/callback?amount=20000")" == 200 ]]
[[ "$(status --interface 127.0.0.20 -X POST "$base/api/v1/inbox/challenge")" == 200 ]]
for action in challenge session poll export; do
    path="/api/v1/inbox/automatic/$action"
    curl --noproxy '*' --interface 127.0.0.21 -fsS -X POST "$base$path?challenge=sentinel" |
        jq -e --arg path "$path?challenge=sentinel" '.role == "cas" and .method == "POST" and .path == $path' >/dev/null
done
[[ "$(status --interface 127.0.0.21 -X POST "$base/api/v1/inbox/automatic/unknown")" == 404 ]]
[[ "$(status --interface 127.0.0.21 "$base/api/v1/inbox/automatic/poll?challenge=sentinel")" == 405 ]]
for _ in {1..12}; do
    automatic_status=$(status --interface 127.0.0.21 -X POST "$base/api/v1/inbox/automatic/poll")
    if [[ "$automatic_status" == 429 ]]; then break; fi
done
[[ "$automatic_status" == 429 ]]
[[ "$(status --interface 127.0.0.21 -X POST "$base/api/v1/inbox/challenge")" == 200 ]]
for number in {1..5}; do
    [[ "$(status --interface 127.0.0.30 "$base/lnurlp/from-one-$number/callback?amount=6000")" == 200 ]]
done
[[ "$(status --interface 127.0.0.30 "$base/lnurlp/from-one-6/callback?amount=6000")" == 429 ]]
for _ in {1..10}; do
    [[ "$(status --interface 127.0.0.30 "$base/lnurlp/fixture-herd/callback?amount=6000")" == 200 ]]
done

kill "$cas_pid"
wait "$cas_pid" 2>/dev/null || true
cas_pid=
check '/.well-known/nostr.json?name=fixture-identity' legacy
check '/lnurlp/fixture-herd/callback?amount=9000' legacy
[[ "$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' "$base/lnurlp/unknown-name/callback?amount=1000&nostr=sentinel")" == 502 ]]
if grep -Fq 'sentinel' "$root/nginx.log" "$root/access.log"; then
    echo 'An invoice query marker reached the Nginx logs' >&2
    exit 1
fi
grep -q 'GET /untouched HTTP/' "$root/access.log"
echo 'Ingress fixture verified per-source and per-destination limits, independent domains and recovery, legacy routing, and callback query redaction.'
