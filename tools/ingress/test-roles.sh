#!/usr/bin/env bash
set -euo pipefail
: "${CAS_DB_SOCKET:?Disposable PostgreSQL socket directory is required}"
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
psql_args=(-h "$CAS_DB_SOCKET" -U "$CAS_DB_USER" -d "$CAS_DB_NAME" -v ON_ERROR_STOP=1)
psql "${psql_args[@]}" -f "$project/deploy/native/create-db.sql" >/dev/null
psql "${psql_args[@]}" -f "$project/deploy/native/create-db.sql" >/dev/null
[[ "$(psql "${psql_args[@]}" -Atc "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'cashu_address'")" == cas_migrate ]]
psql "${psql_args[@]}" -f "$project/deploy/native/roles.sql" >/dev/null 2>&1
psql "${psql_args[@]}" -f "$project/deploy/native/roles.sql" >/dev/null 2>&1
psql "${psql_args[@]}" <<'SQL' >/dev/null
INSERT INTO wallet_route (owner, domain, version, key_id, nonce, encrypted_request)
    VALUES (decode(repeat('11',32),'hex'),'addresses.example.com',1,'fixture',decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'));
INSERT INTO personal_payment (operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,redemption_fee,
    description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest)
    VALUES ('00000000-0000-4000-8000-000000000001','addresses.example.com','new-collision',decode(repeat('11',32),'hex'),
      1,'https://mint.example.com',2000,'0011223344556677',1,decode(repeat('11',32),'hex'),'fixture',
      decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'),decode(repeat('11',32),'hex'));
INSERT INTO personal_payment_job (operation,kind)
    SELECT '00000000-0000-4000-8000-000000000001', kind FROM (VALUES ('issue'),('zap_receipt'),('private_delivery')) AS job(kind);
INSERT INTO personal_publication_input (operation,kind,nonce,ciphertext)
    SELECT operation, kind, decode(repeat('11',12),'hex'), decode(repeat('11',32),'hex')
    FROM personal_payment_job WHERE kind <> 'issue';
SET ROLE cas_web;
SELECT version, public_request FROM wallet_route;
RESET ROLE;
SET ROLE cas_inbox;
SELECT operation, invoice_recorded FROM owner_payment_inbox;
SELECT operation, ciphertext FROM personal_publication_input;
SELECT operation FROM personal_publication_relay;
UPDATE personal_delivery_observation SET refresh_after = clock_timestamp() WHERE false;
RESET ROLE;
SET ROLE cas_delivery;
SELECT p.operation FROM personal_payment p JOIN personal_payment_job j USING (operation)
    WHERE j.kind='private_delivery' FOR UPDATE OF j;
RESET ROLE;
SQL
deny() {
    local sql="$1"
    local output
    if output=$(psql "${psql_args[@]}" -c "$sql" 2>&1); then
        return 1
    fi
    [[ "$output" == *'permission denied'* ]]
}
deny 'SET ROLE cas_web; SELECT encrypted_request FROM wallet_route'
deny 'SET ROLE cas_inbox; SELECT invoice FROM personal_payment'
deny 'SET ROLE cas_delivery; SELECT encrypted_capsule FROM personal_payment'
deny 'SET ROLE cas_signer; SELECT encrypted_proofs FROM personal_issuance'
deny 'SET ROLE cas_inbox; UPDATE personal_delivery_observation SET state = NULL'
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_delivery; SELECT kind FROM personal_payment_job')" == private_delivery ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_signer; SELECT kind FROM personal_publication_input')" == zap_receipt ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_inbox; SELECT kind FROM personal_publication_input')" == private_delivery ]]
echo 'Scoped database roles permit their expected entry paths and deny unrelated material.'
