#!/usr/bin/env bash
set -euo pipefail

# This fixture installs the real unit names and local service identities.
if [[ "${RUNNER_ENVIRONMENT:-}" != github-hosted || "${GITHUB_ACTIONS:-}" != true ]]; then
    echo 'Run the systemd fixture on a disposable GitHub-hosted VM.' >&2
    exit 2
fi

binary=$(realpath -- "${1:?Pass the native CAS executable}")
pg=${2:?Pass the PostgreSQL bin directory}
membership_test=$(realpath -- "${3:?Pass the compiled enrollment test binary}")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
native=$(realpath -- "$here/../../deploy/native")
tls_tools=$(realpath -- "$here/../private-tls")
app=/opt/cashu-address
config=/etc/cashu-address
units=/run/systemd/system
runtime=/run/cas-edge
socket="$runtime/http.sock"
services=(cas-web cas-migrate cas-claimant cas-inbox cas-delivery cas-signer cas-recovery cas-membership)
unit_files=("${services[@]/%/.service}" cas.slice)

for path in "$app" "$config" "$runtime" /run/cas-{claimant,claimant-ops,inbox,recovery,membership} /var/lib/cas-recovery; do
    if [[ -e "$path" || -L "$path" ]]; then
        echo "Fixture path already exists: $path" >&2
        exit 1
    fi
done
for unit in "${unit_files[@]}"; do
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
        sudo -n journalctl "${unit_files[@]/#/-u}" --no-pager -n 60 || true
    fi
    sudo -n systemctl stop "${unit_files[@]}" || true
    sudo -n rm -f -- "${unit_files[@]/#/$units/}"
    sudo -n systemctl daemon-reload || true
    "$pg/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true
    if [[ -n "${tls_pid:-}" ]]; then
        sudo -n kill "$tls_pid" 2>/dev/null || true
        wait "$tls_pid" 2>/dev/null || true
    fi
    sudo -n rm -rf -- "$app" "$config" /run/cas-claimant-ops /var/lib/cas-recovery
    sudo -n rm -rf -- "$root"
}
trap cleanup EXIT

sudo -n systemd-sysusers "$native/sysusers.conf"
sudo -n install -d -m 0755 "$app" "$app/current"
sudo -n install -m 0755 "$binary" "$app/current/cashu-address-server"
sudo -n install -d -m 0711 "$config"
sudo -n install -d -m 0700 "$config/credentials"
for name in migrate web claimant inbox delivery signer recovery membership; do
    sed "s|^CAS_DB_SOCKET=.*|CAS_DB_SOCKET=$root|" "$native/env/$name.env.example" |
        sudo -n tee "$config/$name.env" >/dev/null
    sudo -n chmod 0600 "$config/$name.env"
done
for name in web claimant inbox delivery signer recovery membership; do
    sudo -n install -d -m 0700 "$config/credentials/$name"
done
sudo -n sed -i 's/^CAS_ENROLLMENT_ENABLED=no$/CAS_ENROLLMENT_ENABLED=yes/' "$config/web.env"
sudo -n install -m 0644 "${unit_files[@]/#/$native/systemd/}" "$units/"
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

tls="$root/tls"
mkdir -m 0700 "$tls"
"$tls_tools/credentials.sh" "$tls"
for key in route-key payment-key delivery-handoff-key receipt-handoff-key; do
    dd if=/dev/urandom of="$tls/$key" bs=32 count=1 status=none
done
for role in delivery receipt; do
    openssl rand -hex 32 > "$tls/$role-signing-key"
done
sudo -n install -m 0600 "$tls/route-key" "$config/credentials/web/route-key"
sudo -n install -m 0600 "$tls/"{route-key,payment-key,delivery-handoff-key} "$config/credentials/claimant/"
sudo -n install -m 0600 "$tls/"{delivery-handoff-key,delivery-signing-key} "$config/credentials/delivery/"
sudo -n install -m 0600 "$tls/"{receipt-handoff-key,receipt-signing-key} "$config/credentials/signer/"
sudo -n install -m 0600 "$tls/delivery-handoff-key" "$config/credentials/inbox/delivery-handoff-key"
sudo -n install -m 0600 "$tls/journal-token" "$config/credentials/recovery/journal-token"
sudo -n install -m 0600 "$tls/ca.crt" "$config/credentials/claimant/mint-ca"
sudo -n install -m 0600 "$tls/claimant.pem" "$config/credentials/claimant/mint-client"
sudo -n install -m 0600 "$tls/token" "$config/credentials/claimant/mint-token"
sudo -n install -m 0600 "$tls/ca.crt" "$config/credentials/claimant/journal-ca"
sudo -n install -m 0600 "$tls/journal.pem" "$config/credentials/claimant/journal-client"
sudo -n install -m 0600 "$tls/journal-token" "$config/credentials/claimant/journal-token"
sudo -n systemd-tmpfiles --create "$native/tmpfiles.conf"
sudo -n systemctl start cas-recovery.service cas-inbox.service cas-delivery.service cas-signer.service
printf '%s\n' /run/cas-recovery/http.sock > "$tls/journal-socket"
journal_group=$(getent group cas-recovery-http | cut -d: -f3)
sudo -n setpriv --reuid "$(id -u)" --regid "$(id -g)" --groups "$journal_group" -- \
    python3 "$tls_tools/fixture.py" "$tls" &
tls_pid=$!
for _ in {1..50}; do
    [[ -s "$tls/port" ]] && break
    sleep .1
done
origin="https://127.0.0.1:$(cat "$tls/port")/"
sudo -n sed -i -e "s|^CAS_MINT_PRIVATE_ORIGIN=.*|CAS_MINT_PRIVATE_ORIGIN=$origin|" \
    -e "s|^CAS_JOURNAL_ORIGIN=.*|CAS_JOURNAL_ORIGIN=$origin|" "$config/claimant.env"
{
    printf '%s\n' CAS_CLAIMANT_OPS_ENDPOINT=/run/cas-claimant-ops/http.sock
    printf '%s\n' CAS_INVOICE_KEY=0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798
} | sudo -n tee -a "$config/claimant.env" >/dev/null
printf '%s\n' CAS_CLAIMANT_UPSTREAM=/run/cas-claimant/http.sock CAS_INBOX_UPSTREAM=/run/cas-inbox/http.sock |
    sudo -n tee -a "$config/web.env" >/dev/null
sudo -n systemctl start cas-claimant.service
ops=/run/cas-claimant-ops/http.sock
for _ in {1..50}; do
    response=$(sudo -n -u cas_metrics curl --unix-socket "$ops" --noproxy '*' -sS \
        -w $'\n%{http_code}' http://localhost/ready 2>/dev/null) || true
    status=${response##*$'\n'}
    if [[ "$status" == 200 ]]; then
        break
    fi
    sleep .2
done
printf '%s\n' "${response%$'\n'*}" > "$root/ready.json"
if [[ "$status" != 200 ]]; then
    echo "Claimant readiness returned HTTP ${status:-000}." >&2
    cat "$root/ready.json" >&2
    exit 1
fi
python3 - "$root/ready.json" <<'PY'
import json
import sys

with open(sys.argv[1]) as source:
    ready = json.load(source)
assert ready["ready"]
assert all(ready["checks"][field] for field in ("database", "mint_keyset", "journal_directory"))
PY
if sudo -n -u cas_web curl --unix-socket "$ops" --noproxy '*' -fsS http://localhost/live; then
    echo 'The web service identity could reach the private claimant readiness socket.' >&2
    exit 1
fi
for role in claimant inbox delivery signer recovery; do
    sudo -n systemctl is-active --quiet "cas-$role.service"
done
echo 'Claimant readiness verified its private mint and journal identities. The web identity was denied access to the operations socket.'

edge_gid=$(getent group cas-edge | cut -d: -f3)
as_proxy=(sudo -n setpriv --reuid "$(id -u nobody)" --regid "$(id -g nobody)" --groups "$edge_gid" --)
as_unrelated=(sudo -n setpriv --reuid "$(id -u nobody)" --regid "$(id -g nobody)" --clear-groups --)
assert_socket_denied() {
    local checked_socket=$1
    shift
    "$@" python3 - "$checked_socket" <<'PY'
import socket
import sys

with socket.socket(socket.AF_UNIX) as connection:
    try:
        connection.connect(sys.argv[1])
    except PermissionError:
        pass
    else:
        raise SystemExit("The unrelated fixture identity could connect to the Unix socket")
PY
}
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
    [[ "$("${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -sS -o /dev/null -w '%{http_code}' http://localhost/api/v1/membership/catalog)" == 404 ]]
    "${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS -X POST \
        http://localhost/api/v1/account/challenge > "$root/challenge.json"
    python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["sign_url"].startswith("https://addresses.example.com/api/v1/account/route?challenge=")' "$root/challenge.json"
    "${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS \
        http://localhost/.well-known/lnurlp/missing-fixture-recipient > "$root/discovery.json"
    python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["status"] == "ERROR"' "$root/discovery.json"
    "${as_proxy[@]}" curl --unix-socket "$socket" --noproxy '*' -fsS -X POST \
        -H 'Content-Type: application/json' --data '{"action":"list"}' \
        http://localhost/api/v1/inbox/challenge > "$root/inbox.json"
    python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["sign_url"].startswith("https://addresses.example.com/api/v1/inbox?challenge=")' "$root/inbox.json"
    assert_socket_denied "$socket" "${as_unrelated[@]}"
done
sudo -n systemctl stop cas-web.service
[[ ! -e "$runtime" ]]
if sudo -n journalctl -u cas-signer.service -o cat --no-pager | grep -F 'receipt publication delayed'; then
    echo 'The receipt signer could not read its own queue.' >&2
    exit 1
fi
echo 'The packaged web unit started and restarted. The proxy group reached CAS, another identity was denied, and systemd removed the socket directory on stop.'

sudo -n install -m 0600 "$tls/ca.crt" "$config/credentials/membership/merchant-ca"
sudo -n install -m 0600 "$tls/merchant.pem" "$config/credentials/membership/merchant-client"
sudo -n install -m 0600 "$tls/merchant-token" "$config/credentials/membership/merchant-token"
sudo -n sed -i -e 's/^CAS_MEMBERSHIP_ENABLED=no$/CAS_MEMBERSHIP_ENABLED=yes/' \
    -e 's/^CAS_MEMBER_ADMISSION_ENABLED=no$/CAS_MEMBER_ADMISSION_ENABLED=yes/' \
    -e "s|^CAS_MERCHANT_PRIVATE_ORIGIN=.*|CAS_MERCHANT_PRIVATE_ORIGIN=$origin|" \
    -e 's/^CAS_MEMBER_INVOICE_KEY=$/CAS_MEMBER_INVOICE_KEY=0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798/' \
    "$config/membership.env"
member_socket=/run/cas-membership/http.sock
printf 'CAS_MEMBERSHIP_UPSTREAM=%s\n' "$member_socket" | sudo -n tee -a "$config/web.env" >/dev/null
merchant_path=private/cas-merchant/v1/orders/00000000-0000-4000-8000-000000000001
merchant_probe() {
    (
        umask 077
        printf 'Authorization: Bearer %s\n' "$(cat "$tls/$2")" > "$tls/probe.header"
        curl --noproxy '*' --cacert "$tls/ca.crt" --cert "$tls/$1.crt" --key "$tls/$1.key" \
            -H "@$tls/probe.header" -sS -o /dev/null -w '%{http_code}' "$origin$merchant_path"
    )
}
[[ "$(merchant_probe claimant merchant-token)" == 403 ]]
[[ "$(merchant_probe merchant token)" == 403 ]]
[[ "$(merchant_probe merchant merchant-token)" == 404 ]]
rm -- "$tls/probe.header"

sudo -n systemctl start cas-membership.service cas-web.service
for _ in {1..50}; do
    [[ -S "$member_socket" && -S "$socket" ]] && break
    sleep .1
done
[[ "$(sudo -n stat -c '%U:%G:%a' "$member_socket")" == cas_member:cas-member-http:660 ]]
[[ "$(sudo -n stat -c '%U:%G:%a' /run/cas-membership)" == cas_member:cas-member-http:750 ]]
assert_socket_denied "$member_socket" "${as_proxy[@]}"
sudo -n setpriv --reuid "$(id -u)" --regid "$(id -g)" --groups "$edge_gid" -- \
    env CAS_TEST_SYSTEMD_EDGE="$socket" CAS_TEST_SYSTEMD_MERCHANT="$tls" \
    "$membership_test" --exact native_membership_checkout --ignored --nocapture
echo 'The packaged membership unit accepted an authenticated fixture checkout, waited for redemption evidence and activated the alias through the normal web socket.'
