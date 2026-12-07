#!/usr/bin/env bash
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd "$here/../.."
cargo build --locked --bin cashu-address-server
target=$(cargo metadata --locked --no-deps --format-version=1 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
unit=deploy/native/systemd/cas-web.service
directory_mode=$(sed -n 's/^RuntimeDirectoryMode=//p' "$unit")
unit_umask=$(sed -n 's/^UMask=//p' "$unit")
[[ "$directory_mode" == 0750 && "$unit_umask" == 0077 ]]

# Use otherwise unused numeric identities. No system account is created.
service_uid=49801
proxy_uid=49802
unrelated_uid=49803
access_gid=49804
unrelated_gid=49805
for uid in "$service_uid" "$proxy_uid" "$unrelated_uid"; do
    if getent passwd "$uid" >/dev/null; then
        echo "Disposable UID $uid is already assigned" >&2
        exit 1
    fi
done
for gid in "$access_gid" "$unrelated_gid"; do
    if getent group "$gid" >/dev/null; then
        echo "Disposable GID $gid is already assigned" >&2
        exit 1
    fi
done

as_service=(sudo -n setpriv --reuid "$service_uid" --regid "$access_gid" --clear-groups --no-new-privs --)
as_proxy=(sudo -n setpriv --reuid "$proxy_uid" --regid "$unrelated_gid" --groups "$access_gid" --no-new-privs --)
as_unrelated=(sudo -n setpriv --reuid "$unrelated_uid" --regid "$unrelated_gid" --clear-groups --no-new-privs --)
root=$(mktemp -d /tmp/cas-socket-acl.XXXXXXXX)
runtime="$root/runtime"
socket="$runtime/http.sock"
pidfile="$runtime/server.pid"
stop_server() {
    if [[ -n "${launcher:-}" ]]; then
        local pid
        if pid=$("${as_service[@]}" cat "$pidfile" 2>/dev/null) && [[ "$pid" =~ ^[1-9][0-9]*$ ]]; then
            "${as_service[@]}" kill -TERM "$pid" 2>/dev/null || true
        fi
        wait "$launcher" || true
        launcher=
    fi
}
cleanup() {
    stop_server
    if [[ -d "$runtime" ]]; then
        "${as_service[@]}" rm -f -- "$socket" "$pidfile" || true
        rmdir -- "$runtime" || true
    fi
    rm -rf -- "$root"
}
trap cleanup EXIT
chmod 0711 "$root"
mkdir -m "$directory_mode" "$runtime"
sudo -n chown "$service_uid:$access_gid" "$runtime"
install -m 0755 "$target/debug/cashu-address-server" "$root/server"

# A writable proxy group must be refused before the service creates a socket.
"${as_service[@]}" chmod 0770 "$runtime"
if "${as_service[@]}" env -i CAS_EDGE_ENDPOINT="$socket" /usr/bin/timeout 5s "$root/server" serve > "$root/startup.log" 2>&1; then
    echo 'The native server accepted a group-writable socket directory' >&2
    exit 1
fi
grep -Fq 'socket directory requires owner access and a restricted group' "$root/startup.log"
"${as_service[@]}" chmod "$directory_mode" "$runtime"

for boot in first restart; do
    "${as_service[@]}" env -i CAS_EDGE_ENDPOINT="$socket" /bin/sh -c '
        umask "$1"
        printf "%s\n" "$$" > "$2"
        exec "$3" serve
    ' cas "$unit_umask" "$pidfile" "$root/server" > "$root/$boot.log" 2>&1 &
    launcher=$!
    for _ in {1..50}; do
        if [[ "$("${as_service[@]}" stat -c '%u:%g:%a' "$socket" 2>/dev/null)" == "$service_uid:$access_gid:660" ]]; then
            break
        fi
        sleep .1
    done
    [[ "$("${as_service[@]}" stat -c '%u:%g:%a' "$socket")" == "$service_uid:$access_gid:660" ]]
    "${as_proxy[@]}" test ! -w "$runtime"
    [[ "$("${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS -o /dev/null -w '%{http_code}' http://localhost/healthz)" == 204 ]]

    "${as_unrelated[@]}" python3 - "$socket" <<'PY'
import socket
import sys

with socket.socket(socket.AF_UNIX) as connection:
    try:
        connection.connect(sys.argv[1])
    except PermissionError:
        pass
    else:
        raise SystemExit("Unrelated identity unexpectedly connected to the native CAS socket.")
PY
    stop_server
    "${as_service[@]}" rm -f -- "$socket" "$pidfile"
done
echo 'Native CAS started twice under a dedicated UID. The proxy group connected and an unrelated UID was denied.'
