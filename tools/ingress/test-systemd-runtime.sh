#!/usr/bin/env bash
set -euo pipefail

# This fixture installs the real unit names and local service identities.
if [[ "${RUNNER_ENVIRONMENT:-}" != github-hosted || "${GITHUB_ACTIONS:-}" != true ]]; then
    echo 'Run the systemd fixture on a disposable GitHub-hosted VM.' >&2
    exit 2
fi

binary=$(realpath -- "${1:?Pass the native CAS executable}")
pg=${2:?Pass the PostgreSQL bin directory}
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
native=$(realpath -- "$here/../../deploy/native")
app=/opt/cashu-address
config=/etc/cashu-address
units=/run/systemd/system
runtime=/run/cas-edge
socket="$runtime/http.sock"

for path in "$app" "$config" "$runtime"; do
    if [[ -e "$path" || -L "$path" ]]; then
        echo "Fixture path already exists: $path" >&2
        exit 1
    fi
done
for unit in cas-migrate.service cas-web.service cas.slice; do
    # systemd can synthesize an empty slice when queried by name.
    if systemctl cat "$unit" >/dev/null 2>&1 || systemctl is-active --quiet "$unit"; then
        echo "Fixture unit already exists: $unit" >&2
        exit 1
    fi
done
root=$(sudo -n mktemp -d /run/cas-systemd.XXXXXXXX)
sudo -n chown "$(id -u):$(id -g)" "$root"
chmod 0711 "$root"
cleanup() {
    result=$?
    if (( result != 0 )); then
        sudo -n journalctl -u cas-migrate.service -u cas-web.service --no-pager -n 40 || true
    fi
    sudo -n systemctl stop cas-web.service cas-migrate.service cas.slice || true
    sudo -n rm -f -- "$units/cas-web.service" "$units/cas-migrate.service" "$units/cas.slice"
    sudo -n systemctl daemon-reload || true
    "$pg/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    sudo -n rm -rf -- "$app" "$config"
    sudo -n rm -rf -- "$root"
}
trap cleanup EXIT

sudo -n systemd-sysusers "$native/sysusers.conf"
sudo -n install -d -m 0755 "$app" "$app/current"
sudo -n install -m 0755 "$binary" "$app/current/cashu-address-server"
sudo -n install -d -m 0700 "$config" "$config/credentials" "$config/credentials/web"
for name in migrate web; do
    sed "s|^CAS_DB_SOCKET=.*|CAS_DB_SOCKET=$root|" "$native/env/$name.env.example" |
        sudo -n tee "$config/$name.env" >/dev/null
done
sudo -n sed -i 's/^CAS_ENROLLMENT_ENABLED=no$/CAS_ENROLLMENT_ENABLED=yes/' "$config/web.env"
sudo -n install -m 0600 /dev/null "$config/credentials/web/route-key"
sudo -n dd if=/dev/urandom of="$config/credentials/web/route-key" bs=32 count=1 status=none
sudo -n install -m 0644 "$native/systemd/"{cas-migrate.service,cas-web.service,cas.slice} "$units/"
sudo -n systemctl daemon-reload

"$pg/initdb" -D "$root/db" -U "$(id -un)" --no-locale --encoding=UTF8 \
    --auth-local=peer --auth-host=scram-sha-256 >/dev/null
cat "$native/pg_hba.conf.example" "$root/db/pg_hba.conf" > "$root/pg_hba.conf"
mv "$root/pg_hba.conf" "$root/db/pg_hba.conf"
"$pg/pg_ctl" -D "$root/db" -l "$root/postgres.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
psql=("$pg/psql" -X -q -v ON_ERROR_STOP=1 -h "$root")
"${psql[@]}" -d postgres -f "$native/create-db.sql" >/dev/null
sudo -n systemctl start cas-migrate.service
sudo -n -u cas_migrate "${psql[@]}" -d cashu_address -f - < "$native/roles.sql"
applied=$(sudo -n -u cas_migrate "${psql[@]}" -At -d cashu_address \
    -c 'SELECT count(*) FROM _sqlx_migrations WHERE success')
expected=$(find "$here/../../migrations" -maxdepth 1 -type f -name '*.sql' | wc -l)
[[ "$applied" -eq "$expected" ]]
if sudo -n -u nobody "${psql[@]}" -U cas_web -d cashu_address -c 'SELECT 1' >/dev/null 2>&1; then
    echo 'The peer-authenticated web role accepted an unrelated OS identity.' >&2
    exit 1
fi
echo "The packaged migration unit applied $applied migrations over PostgreSQL peer authentication."

edge_gid=$(getent group cas-edge | cut -d: -f3)
as_proxy=(sudo -n setpriv --reuid "$(id -u nobody)" --regid "$(id -g nobody)" --groups "$edge_gid" --)
as_unrelated=(sudo -n setpriv --reuid "$(id -u nobody)" --regid "$(id -g nobody)" --clear-groups --)
last_pid=
for action in start restart; do
    sudo -n systemctl "$action" cas-web.service
    for _ in {1..50}; do
        [[ -S "$socket" ]] && break
        sleep .1
    done
    pid=$(systemctl show -p MainPID --value cas-web.service)
    [[ "$pid" =~ ^[1-9][0-9]*$ && "$pid" != "$last_pid" ]]
    last_pid=$pid
    sudo -n awk '/^NoNewPrivs:/ {found=($2 == 1)} END {exit !found}' "/proc/$pid/status"
    [[ "$(sudo -n stat -c '%U:%G:%a' "$socket")" == cas_web:cas-edge:660 ]]
    [[ "$(sudo -n stat -c '%U:%G:%a' "$runtime")" == cas_web:cas-edge:750 ]]
    "${as_proxy[@]}" test ! -w "$runtime"
    [[ "$("${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS -o /dev/null -w '%{http_code}' http://localhost/healthz)" == 204 ]]
    "${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS -X POST \
        http://localhost/api/v1/account/challenge > "$root/challenge.json"
    python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["sign_url"].startswith("https://addresses.example.com/api/v1/account/route?challenge=")' "$root/challenge.json"
    "${as_unrelated[@]}" python3 - "$socket" <<'PY'
import socket
import sys

with socket.socket(socket.AF_UNIX) as connection:
    try:
        connection.connect(sys.argv[1])
    except PermissionError:
        pass
    else:
        raise SystemExit("An unrelated identity could connect to CAS")
PY
done
sudo -n systemctl stop cas-web.service
[[ ! -e "$runtime" ]]
echo 'The packaged web unit started and restarted. The proxy group reached CAS, another identity was denied, and systemd removed the socket directory on stop.'
