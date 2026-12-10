#!/usr/bin/env bash
# Validate only the added migration/roles against a disposable PG instance.
# Pass the verified 8d863a baseline binary to apply the preceding 25 migrations.
set -euo pipefail
umask 077
pg=$(realpath "${1:?pass PostgreSQL bin directory}")
binary=$(realpath "${2:?pass exact predecessor native binary}")
mode=${3:-}
[[ -z "$mode" || "$mode" == --signed ]]
project=$(realpath "$(dirname -- "${BASH_SOURCE[0]}")/../..")
os_user=$(id -un)
[[ "$os_user" =~ ^[a-zA-Z0-9_-]+$ ]]
root=$(mktemp -d)
trap '"$pg/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true; rm -rf -- "$root"' EXIT
"$pg/initdb" -D "$root/db" --no-locale --encoding=UTF8 \
    --auth-local=peer --auth-host=reject --username="$os_user" > "$root/init.log"
# SQLx role pools use the scoped login names through this fixture socket.
printf 'direct_fixture %s cas_web\ndirect_fixture %s cas_inbox\n' "$os_user" "$os_user" >> "$root/db/pg_ident.conf"
{
    printf '%s\n' 'local all cas_web,cas_inbox peer map=direct_fixture'
    cat "$root/db/pg_hba.conf"
} > "$root/hba.new"
mv -- "$root/hba.new" "$root/db/pg_hba.conf"
"$pg/pg_ctl" -D "$root/db" -l "$root/pg.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null || { cat "$root/pg.log" >&2; exit 1; }
psql=("$pg/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root" -U "$(id -un)" -d postgres)
"${psql[@]}" -f "$project/deploy/native/create-db.sql"
for role in cas_web cas_inbox; do
    [[ $("$pg/psql" -XqAt -h "$root" -U "$role" -d postgres -c 'SELECT current_user') == "$role" ]]
done
env -i PATH=/usr/bin:/bin CAS_DB_SOCKET="$root" CAS_DB_USER="$(id -un)" CAS_DB_NAME=postgres \
    "$binary" migrate
[[ $("${psql[@]}" -c 'SELECT count(*) FROM _sqlx_migrations WHERE success') == 25 ]]
"${psql[@]}" -1 -f "$project/migrations/0026_direct_cashu_consent.sql"
"${psql[@]}" -f "$project/deploy/native/roles.sql"
"${psql[@]}" -f "$project/deploy/native/roles.sql"
"${psql[@]}" <<'SQL'
BEGIN;
INSERT INTO account(pubkey) SELECT decode(repeat(h,32),'hex') FROM (VALUES ('01'),('02')) t(h);
INSERT INTO address(domain,name,owner,kind) VALUES
    ('lightning-goats.com','fixture-free',decode(repeat('01',32),'hex'),'free'),
    ('lightning-goats.com','other-free',decode(repeat('02',32),'hex'),'free');
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request,public_request) VALUES
    (decode(repeat('01',32),'hex'),'lightning-goats.com',1,'fixture',decode(repeat('00',12),'hex'),decode(repeat('01',17),'hex'),'unrelated legacy flag'),
    (decode(repeat('02',32),'hex'),'lightning-goats.com',1,'fixture',decode(repeat('00',12),'hex'),decode(repeat('02',17),'hex'),NULL);
SET ROLE cas_web;
DO $$
BEGIN
    ASSERT NOT has_column_privilege('cas_web', 'wallet_route', 'encrypted_request', 'SELECT');
    ASSERT NOT has_table_privilege('cas_inbox', 'direct_cashu_route', 'SELECT');
    ASSERT NOT has_table_privilege('cas_claimant', 'direct_cashu_consent', 'SELECT');
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 0, 'legacy flag must not grant direct consent';
END $$;
INSERT INTO direct_cashu_consent VALUES
    ('lightning-goats.com','fixture-free',decode(repeat('01',32),'hex'),1);
DO $$
BEGIN
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 1;
    ASSERT (SELECT count(*) FROM direct_cashu_route WHERE name='other-free') = 0;
    ASSERT (SELECT version FROM direct_cashu_route WHERE name='fixture-free') = 1;
    BEGIN
        INSERT INTO direct_cashu_consent VALUES
          ('lightning-goats.com','other-free',decode(repeat('01',32),'hex'),1);
        RAISE EXCEPTION 'cross-owner alias accepted';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
END $$;
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
VALUES (decode(repeat('01',32),'hex'),'lightning-goats.com',2,'fixture',decode(repeat('00',12),'hex'),decode(repeat('03',17),'hex'));
DO $$ BEGIN
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 0, 'stale consent must not resolve';
END $$;
INSERT INTO direct_cashu_consent VALUES
    ('lightning-goats.com','fixture-free',decode(repeat('01',32),'hex'),2)
ON CONFLICT(domain,name) DO UPDATE SET route_version=EXCLUDED.route_version;
DO $$ BEGIN
    ASSERT (SELECT version FROM direct_cashu_route WHERE name='fixture-free') = 2;
END $$;
RESET ROLE;
UPDATE account SET suspended_at=now() WHERE pubkey=decode(repeat('01',32),'hex');
DO $$ BEGIN
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 0, 'suspended owner must not resolve';
END $$;
UPDATE account SET suspended_at=NULL WHERE pubkey=decode(repeat('01',32),'hex');
UPDATE address SET active=false WHERE name='fixture-free';
DO $$ BEGIN
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 0, 'inactive alias must not resolve';
END $$;
UPDATE address SET active=true WHERE name='fixture-free';
SET ROLE cas_web;
DELETE FROM direct_cashu_consent WHERE name='fixture-free';
DO $$ BEGIN
    ASSERT (SELECT count(*) FROM direct_cashu_route) = 0, 'revoked consent must not resolve';
END $$;
ROLLBACK;
SQL
printf '%s\n' 'PASS migration 0026 and cas_web grants: legacy flag isolated, per-alias scope, rotation, suspension, inactive address and revoke'

if [[ "$mode" == --signed ]]; then
    if ! command -v cargo >/dev/null || ! command -v rustc >/dev/null; then
        printf '%s\n' 'BLOCKED signed HTTP test: Cargo and rustc are required' >&2
        exit 127
    fi
    cd "$project"
    DATABASE_URL="postgresql://$os_user@localhost/postgres?host=$root" \
        CAS_TEST_PG_BIN="$pg" CARGO_NET_OFFLINE=true \
        cargo test --locked --test enrollment \
        direct_cashu_signed_consent_is_scoped_revocable_and_versioned -- --exact --nocapture
fi
