#!/usr/bin/env bash
# Schema-28 negative control only. No issuer, no application credentials.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../.."
bin=$(realpath "${1:?PostgreSQL 18 bin directory}")
root=$(mktemp -d /tmp/cas-admission.XXXXXXXX)
trap '"$bin/pg_ctl" -D "$root/db" -m immediate -w stop >/dev/null 2>&1 || true; rm -rf -- "$root"' EXIT
unset PGHOST PGPORT PGSERVICE PGUSER PGOPTIONS PGDATABASE PGPASSWORD PGPASSFILE
"$bin/initdb" -D "$root/db" -U fixture --no-locale --encoding=UTF8 --auth-local=trust --auth-host=reject >"$root/init.log"
"$bin/pg_ctl" -D "$root/db" -l "$root/server.log" \
    -o "-c listen_addresses='' -c unix_socket_directories='$root'" -w start >/dev/null
run_sql() {
    "$bin/psql" -XqAt -v ON_ERROR_STOP=1 -h "$root" -U "$1" -d "$2" "${@:3}"
}
run_sql fixture postgres -f deploy/native/create-db.sql
for file in migrations/00{01..28}_*.sql; do
    run_sql cas_migrate cashu_address -f "$file"
done
sed -e '/^GRANT SELECT (guest_since) ON address/d' \
    -e '/^GRANT SELECT ON guest_automatic_inbox TO cas_inbox;$/d' \
    -e '/^GRANT INSERT ON guest_automatic_permission TO cas_claimant;$/d' \
    deploy/native/roles.sql >"$root/roles-28.sql"
echo "e555ef98a477e242a1ee9f7b4b1f3e23c8ff27516cca74c1e0ce5ac24cafecaa  $root/roles-28.sql" | sha256sum --check --status
run_sql cas_migrate cashu_address -f "$root/roles-28.sql"
run_sql cas_web cashu_address <<'SQL'
INSERT INTO account(pubkey) VALUES (decode(repeat('11',32),'hex'));
INSERT INTO address(domain,name,owner,kind)
    VALUES ('example.invalid','incumbent',decode(repeat('11',32),'hex'),'free');
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
    SELECT owner,domain,1,'test',decode(repeat('10',12),'hex'),decode(repeat('0a',32),'hex') FROM address;
SQL
# Take the oldest checkpoint first, before the guest even has a binding.
run_sql fixture postgres -c "CREATE DATABASE before_binding TEMPLATE cashu_address"
run_sql cas_web cashu_address <<'SQL'
INSERT INTO account(pubkey) VALUES (decode(repeat('22',32),'hex'));
INSERT INTO address(domain,name,owner,kind)
    VALUES ('example.invalid','guest',decode(repeat('22',32),'hex'),'free');
INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
    SELECT owner,domain,1,'test',decode(repeat('20',12),'hex'),decode(repeat('0b',32),'hex')
    FROM address WHERE name='guest';
SQL
run_sql fixture postgres -c "CREATE DATABASE before_payment TEMPLATE cashu_address"
[[ $(run_sql cas_web before_binding -c "SELECT count(*) FROM address WHERE name='guest'") == 0 ]]
for db in cashu_address before_payment; do
    # Identity and amounts here are fictional. The positive test uses native AEAD imports.
    run_sql cas_claimant "$db" <<'SQL'
INSERT INTO personal_payment(operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,
 redemption_fee,description_hash,zap_event,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
 journal_confirmed_at,quote_id,invoice,payment_hash,invoice_expires_at,paid_at,delivery_admitted_at)
 SELECT ('00000000-0000-4000-8000-00000000000'||n)::uuid,domain,name,owner,1,'https://mint.invalid',3000,
 '0000000000000000',1,sha256(int4send(n)),case when n=2 then sha256(int4send(42)) end,'test',
 decode(repeat('00',12),'hex'),sha256(int4send(n)),sha256(int4send(n)),now(),'fixture-'||n,'stub',
 sha256(int4send(n)),1800000000,now(),case when current_database()='cashu_address' then now() end
 FROM address CROSS JOIN generate_series(1,2) n WHERE name='guest';
INSERT INTO personal_issuance(operation,key_id,nonce,encrypted_proofs)
 SELECT operation,'test',decode(repeat('22',12),'hex'),sha256(uuid_send(operation)) FROM personal_payment;
SQL
    result=$(run_sql cas_inbox "$db" -c "SELECT count(*),count(automatic_admitted_at) FROM owner_payment_inbox
        WHERE name='guest' AND owner=decode(repeat('22',32),'hex') AND paid AND invoice_recorded")
    if [[ $db == cashu_address ]]; then
        [[ $result == '2|1' ]]
    else
        [[ $result == '2|0' ]]
    fi
done
if run_sql cas_inbox before_payment -c "SELECT invoice FROM personal_payment" >"$root/denied" 2>&1; then
    exit 1
fi
grep -q 'permission denied' "$root/denied"
echo 'REPRODUCED schema 28: two obligations, one automatic before, none after. No timestamp for a cutoff-scoped manual guest. Direct base-table access denied.'
