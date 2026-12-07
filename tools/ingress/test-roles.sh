#!/usr/bin/env bash
set -euo pipefail
: "${CAS_DB_SOCKET:?Disposable PostgreSQL socket directory is required}"
binary=${1:?Pass the built server binary}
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
INSERT INTO personal_payment (operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,redemption_fee,
    description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
    journal_confirmed_at,quote_id,invoice,payment_hash,invoice_expires_at,paid_at)
    SELECT ('00000000-0000-4000-8000-00000000000' || n)::uuid,
      domain,name,owner,route_version,mint,n * 1000,keyset_id,redemption_fee,
      description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
      now(),'fixture-quote-' || n,'fixture-invoice-' || n,
      decode(repeat('0' || n,32),'hex'),extract(epoch FROM now() + interval '1 day')::bigint,now()
    FROM personal_payment CROSS JOIN (VALUES (2), (3)) AS samples(n);
INSERT INTO personal_issuance (operation, key_id, nonce, encrypted_proofs)
    VALUES ('00000000-0000-4000-8000-000000000003','fixture',
      decode(repeat('11',12),'hex'),decode(repeat('11',32),'hex'));
UPDATE personal_payment SET paid_at = now() - interval '5 minutes'
    WHERE operation = '00000000-0000-4000-8000-000000000002';
UPDATE personal_payment_job SET lease_token='00000000-0000-4000-8000-000000000019',
    lease_until=now() - interval '2 minutes', attempts=2
    WHERE operation = '00000000-0000-4000-8000-000000000001' AND kind = 'issue';
INSERT INTO membership_order (operation,owner,domain,rail,amount_sat,term_seconds,grace_seconds,
    alias_limit,expires_unix,checkout_ref,checkout_payload,next_check_at)
    VALUES ('00000000-0000-4000-8000-000000000020',decode(repeat('11',32),'hex'),
        'addresses.example.com','lightning',100,86400,0,1,extract(epoch FROM now()-interval '4 minutes')::bigint,
        repeat('a',64),'fixture-checkout',now()-interval '1 minute');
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
deny 'SET ROLE cas_inbox; UPDATE personal_delivery_observation SET recovery_target_nonce = NULL'
deny "SET ROLE cas_web; SELECT queue_verified_recovery_transport(NULL,NULL,NULL,NULL,NULL)"
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_inbox; SELECT queue_verified_recovery_transport(NULL,NULL,NULL,NULL,NULL)')" == f ]]
[[ "$(psql "${psql_args[@]}" -qAt <<'SQL'
BEGIN;
INSERT INTO personal_payment_job(operation,kind) VALUES ('00000000-0000-4000-8000-000000000003','private_delivery');
INSERT INTO personal_publication_input(operation,kind,nonce,ciphertext)
    VALUES ('00000000-0000-4000-8000-000000000003','private_delivery',decode(repeat('33',12),'hex'),decode(repeat('33',20),'hex'));
INSERT INTO personal_delivery_observation(operation) VALUES ('00000000-0000-4000-8000-000000000003');
SET LOCAL ROLE cas_inbox;
SELECT queue_verified_recovery_transport('00000000-0000-4000-8000-000000000003','addresses.example.com',
    decode(repeat('11',32),'hex'),decode(repeat('22',12),'hex'),decode(repeat('22',20),'hex'));
ROLLBACK;
SQL
)" == t ]]
deny 'SET ROLE cas_metrics; SELECT operation FROM personal_payment'
deny 'SET ROLE cas_metrics; SELECT ciphertext FROM personal_publication_input'
deny 'SET ROLE cas_metrics; UPDATE personal_payment_job SET finished_at = NULL'
deny 'SET ROLE cas_web; SELECT * FROM cas_keyset_issuance_backlog'
deny 'SET ROLE cas_web; SELECT * FROM public.cas_prune_expired_challenges()'
deny 'SET ROLE cas_cleanup; SELECT digest FROM enrollment_challenge'
deny 'SET ROLE cas_cleanup; DELETE FROM enrollment_challenge'
deny 'SET ROLE cas_cleanup; SELECT digest FROM organization_domain_claim'
deny 'SET ROLE cas_cleanup; DELETE FROM personal_payment'
psql "${psql_args[@]}" <<'SQL' >/dev/null
INSERT INTO enrollment_challenge (digest, domain, expires_at, consumed_at)
    SELECT decode(lpad(to_hex(id), 64, '0'), 'hex'), 'cleanup.example.test',
        now() - interval '26 hours', CASE WHEN id = 1 THEN now() - interval '27 hours' END
    FROM generate_series(1, 1001) AS id;
INSERT INTO enrollment_challenge (digest, domain, expires_at, consumed_at) VALUES
    (decode(repeat('cc',32),'hex'),'cleanup.example.test',now() + interval '2 minutes',NULL),
    (decode(repeat('dd',32),'hex'),'cleanup.example.test',now() - interval '2 minutes',now() - interval '3 minutes');
INSERT INTO organization_domain_claim (domain, owner, digest, expires_at, billing_domain) VALUES
    ('old.cleanup.example.test',decode(repeat('11',32),'hex'),decode(repeat('aa',32),'hex'),
        now() - interval '25 hours','addresses.example.com'),
    ('fresh.cleanup.example.test',decode(repeat('11',32),'hex'),decode(repeat('bb',32),'hex'),
        now() + interval '23 hours','addresses.example.com');
SQL
[[ "$(CAS_DB_USER=cas_cleanup "$binary" prune-expired-challenges)" == \
    'Removed 1000 expired signing challenges and 1 expired domain claims.' ]]
[[ "$(CAS_DB_USER=cas_cleanup "$binary" prune-expired-challenges)" == \
    'Removed 1 expired signing challenges and 0 expired domain claims.' ]]
[[ "$(CAS_DB_USER=cas_cleanup "$binary" prune-expired-challenges)" == \
    'Removed 0 expired signing challenges and 0 expired domain claims.' ]]
[[ "$(psql "${psql_args[@]}" -qAtc "SELECT count(*) FROM enrollment_challenge WHERE domain = 'cleanup.example.test'")" == 2 ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SELECT domain FROM organization_domain_claim')" == fresh.cleanup.example.test ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SELECT count(*) FROM personal_payment')" == 3 ]]
deny 'SET ROLE cas_web; SELECT summary FROM cas_operator_summary'
deny 'SET ROLE cas_member; SELECT encrypted_request FROM wallet_route'
deny 'SET ROLE cas_member; SELECT invoice FROM personal_payment'
deny 'SET ROLE cas_member; SELECT encrypted_proofs FROM personal_issuance'
deny 'SET ROLE cas_member; SELECT body FROM creator_webhook_delivery'
deny 'SET ROLE cas_webhook; SELECT invoice FROM personal_payment'
deny 'SET ROLE cas_webhook; UPDATE creator_webhook_delivery SET body = NULL'
deny 'SET ROLE cas_claimant; SELECT destination FROM creator_webhook_worker_targets'
deny 'SET ROLE cas_organization; SELECT encrypted_request FROM wallet_route'
deny 'SET ROLE cas_organization; SELECT invoice FROM personal_payment'
deny 'SET ROLE cas_organization; UPDATE organization_domain SET owner = NULL'
deny 'SET ROLE cas_organization; SELECT token_digest FROM organization_automation_token'
deny 'SET ROLE cas_organization_automation; SELECT encrypted_request FROM wallet_route'
deny 'SET ROLE cas_organization_automation; SELECT invoice FROM personal_payment'
deny 'SET ROLE cas_organization_automation; UPDATE organization_settlement_event SET amount_sat = 0'
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_organization_automation; SELECT count(*) FROM organization_automation_authorization')" == 0 ]]
deny "SET ROLE cas_organization; INSERT INTO address (domain,name,kind) VALUES ('customer.example.test','wrong','reserved')"
psql "${psql_args[@]}" -c "
    BEGIN;
    INSERT INTO membership_term (owner,domain,plan,active_until,grace_until,alias_limit)
    VALUES (decode(repeat('11',32),'hex'),'addresses.example.com','organization',
        now()+interval '1 day',now()+interval '2 days',2);
    SET LOCAL ROLE cas_organization;
    INSERT INTO organization_domain (domain, owner, digest, verified_until, billing_domain)
    VALUES ('customer.example.test',decode(repeat('11',32),'hex'),decode(repeat('22',32),'hex'),now()+interval '5 minutes','addresses.example.com');
    INSERT INTO organization_recipient (domain, name, recipient, invited_by, expires_at, accepted_at)
    VALUES ('customer.example.test','receiver',decode(repeat('11',32),'hex'),
        decode(repeat('11',32),'hex'),now()+interval '1 day',now());
    INSERT INTO organization_address_write (domain,name,owner,kind)
    VALUES ('customer.example.test','receiver',decode(repeat('11',32),'hex'),'alias');
    INSERT INTO organization_automation_token (id,token_digest,issuer,domain,scope,share_amount,expires_at)
    VALUES ('00000000-0000-4000-8000-000000000016',decode(repeat('33',32),'hex'),
        decode(repeat('11',32),'hex'),'customer.example.test','domain_status',false,now()+interval '1 day');
    SET LOCAL ROLE cas_organization_automation;
    SELECT scope FROM organization_automation_authorization;
    ROLLBACK;
" >/dev/null
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_webhook; SELECT count(*) FROM creator_webhook_worker_targets')" == 0 ]]
psql "${psql_args[@]}" -c "
    BEGIN;
    INSERT INTO membership_alias (domain, name, owner, kind)
    VALUES ('addresses.example.com','fixture-webhook',decode(repeat('11',32),'hex'),'alias');
    INSERT INTO creator_campaign (domain,name,owner)
    VALUES ('addresses.example.com','fixture-webhook',decode(repeat('11',32),'hex'));
    INSERT INTO membership_term (owner,domain,plan,active_until,grace_until,alias_limit)
    VALUES (decode(repeat('11',32),'hex'),'addresses.example.com','creator',
        now()+interval '1 day',now()+interval '2 days',1);
    SET LOCAL ROLE cas_member;
    INSERT INTO creator_webhook_subscription (id,domain,campaign,owner,destination,share_amount)
    VALUES ('00000000-0000-4000-8000-000000000010','addresses.example.com','fixture-webhook',
        decode(repeat('11',32),'hex'),'https://events.example.com/v1',false);
    RESET ROLE;
    INSERT INTO personal_payment (operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,redemption_fee,
        description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
        journal_confirmed_at,quote_id,invoice,payment_hash,invoice_expires_at)
    SELECT '00000000-0000-4000-8000-000000000011',domain,'fixture-webhook',owner,route_version,mint,amount_msat,
        keyset_id,redemption_fee,description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
        now(),'fixture-webhook-quote','fixture-webhook-invoice',sha256(convert_to('fixture-webhook','UTF8')),9999999999
    FROM personal_payment WHERE operation='00000000-0000-4000-8000-000000000002';
    SET LOCAL ROLE cas_claimant;
    UPDATE personal_payment SET paid_at = clock_timestamp()
    WHERE operation='00000000-0000-4000-8000-000000000011';
    RESET ROLE;
    SET LOCAL ROLE cas_member;
    UPDATE creator_webhook_subscription SET revoked_at = clock_timestamp();
    RESET ROLE;
    SET LOCAL ROLE cas_webhook;
    SELECT event_id FROM creator_webhook_delivery WHERE outcome = 'revoked';
    ROLLBACK;
" > /dev/null
deny 'SET ROLE cas_web; SELECT token_digest FROM creator_overlay'
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_member; SELECT count(*) FROM creator_daily_totals')" == 0 ]]
deny 'SET ROLE cas_member; UPDATE address SET owner = NULL'
deny "SET ROLE cas_member; INSERT INTO address (domain, name, kind) VALUES ('addresses.example.com', 'bypass', 'reserved')"
psql "${psql_args[@]}" -c "
    BEGIN;
    SET LOCAL ROLE cas_member;
    INSERT INTO membership_alias (domain, name, owner, kind)
    VALUES ('addresses.example.com','fixture-alias',decode(repeat('11',32),'hex'),'alias')
    ON CONFLICT DO NOTHING;
    ROLLBACK;
" >/dev/null
deny 'SET ROLE cas_claimant; UPDATE personal_delivery_observation SET state = NULL'
psql "${psql_args[@]}" -c "
    BEGIN;
    SET LOCAL ROLE cas_claimant;
    INSERT INTO personal_delivery_observation (operation, refresh_after)
    VALUES ('00000000-0000-4000-8000-000000000001', clock_timestamp())
    ON CONFLICT (operation) DO UPDATE SET refresh_after = EXCLUDED.refresh_after,
        next_observation_at = EXCLUDED.next_observation_at
    WHERE personal_delivery_observation.state <> 'spent';
    ROLLBACK;
" >/dev/null
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_delivery; SELECT kind FROM personal_payment_job')" == private_delivery ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_signer; SELECT kind FROM personal_publication_input')" == zap_receipt ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_claimant; SELECT kind FROM personal_publication_input')" == zap_receipt ]]
deny 'SET ROLE cas_claimant; SELECT ciphertext FROM personal_publication_input'
deny 'SET ROLE cas_web; SELECT ciphertext FROM cas_open_receipt_handoffs'
deny 'SET ROLE cas_metrics; SELECT ciphertext FROM cas_open_receipt_handoffs'
[[ "$(psql "${psql_args[@]}" -qAtc "SELECT has_column_privilege('cas_claimant', 'cas_open_receipt_handoffs', 'ciphertext', 'UPDATE')")" == f ]]
[[ "$(psql "${psql_args[@]}" -qAt <<'SQL'
BEGIN;
UPDATE personal_payment SET zap_event = decode(repeat('33',32),'hex')
  WHERE operation = '00000000-0000-4000-8000-000000000001';
SET LOCAL ROLE cas_claimant;
SELECT count(*) FROM cas_open_receipt_handoffs;
ROLLBACK;
SQL
)" == 1 ]]
[[ "$(psql "${psql_args[@]}" -qAtc 'SET ROLE cas_inbox; SELECT kind FROM personal_publication_input')" == private_delivery ]]
CAS_DB_USER=cas_metrics "$binary" report | python3 -c '
import json
import sys

summary = json.load(sys.stdin)
assert set(summary) == {"schema_version", "generated_at", "payments", "pending_jobs",
                        "proof_observations", "proof_check_lag", "relay_publications",
                        "membership_reconciliation", "database_bytes", "pending_issuance_by_keyset",
                        "invoice_poll_oldest_due_seconds", "paid_zaps_missing_handoff"}
assert summary["schema_version"] == 4
assert summary["invoice_poll_oldest_due_seconds"] == {"current": 0, "expired": 0}
assert summary["paid_zaps_missing_handoff"] == 0
assert summary["pending_issuance_by_keyset"] == {
    "0011223344556677": {"quotes_without_invoice": 1, "unpaid_invoices": 0,
                         "paid_unissued": 1, "paid_unissued_sats": 2},
}
assert summary["payments"]["unconfirmed_journal_records"] == 1
assert summary["payments"]["paid_unissued_sats"] == 2
assert summary["payments"]["oldest_paid_unissued_seconds"] >= 300
assert summary["payments"]["issued_pending_publication_sats"] == 2
assert summary["pending_jobs"]["issue"]["count"] == 1
assert summary["pending_jobs"]["issue"]["due_unleased"] == 1
assert summary["pending_jobs"]["issue"]["expired_leases"] == 1
assert summary["pending_jobs"]["issue"]["retrying"] == 1
assert summary["proof_observations"] == {}
assert summary["proof_check_lag"]["never_observed"] == 0
assert summary["membership_reconciliation"]["unreconciled_checkouts"] == 1
assert summary["membership_reconciliation"]["expired_unreconciled_checkouts"] == 1
assert summary["membership_reconciliation"]["oldest_due_lag_seconds"] >= 60
assert summary["relay_publications"]["acknowledgments_last_hour"] == 0
assert summary["database_bytes"] > 0
assert "fixture-checkout" not in json.dumps(summary)
'
echo 'Scoped database roles permit their expected entry paths and deny unrelated material.'
