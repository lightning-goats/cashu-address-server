-- Apply in the dedicated CAS database as its owner, after migrations.
-- Login roles must be provisioned separately with PostgreSQL peer authentication.
\set ON_ERROR_STOP on
BEGIN;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO cas_web, cas_claimant, cas_inbox, cas_delivery, cas_signer, cas_metrics, cas_member, cas_webhook, cas_organization, cas_organization_automation;
GRANT SELECT ON cas_operator_summary TO cas_metrics;
GRANT SELECT ON cas_keyset_issuance_backlog TO cas_metrics;
GRANT SELECT ON cas_invoice_poll_lag TO cas_metrics;
GRANT SELECT ON cas_receipt_handoff_health TO cas_metrics;
GRANT SELECT ON cas_open_receipt_handoffs TO cas_claimant;
GRANT USAGE ON SCHEMA public TO cas_cleanup;
GRANT EXECUTE ON FUNCTION public.cas_prune_expired_challenges() TO cas_cleanup;
GRANT SELECT ON payable_address TO cas_web, cas_claimant;
GRANT SELECT ON organization_routing_domain, organization_recipient_binding TO cas_web, cas_claimant;
GRANT SELECT ON organization_routing_domain TO cas_organization;
GRANT SELECT ON organization_subscription TO cas_organization;
GRANT SELECT (pubkey, suspended_at) ON account TO cas_organization;
GRANT SELECT (domain, name, owner, kind) ON address TO cas_organization;
GRANT INSERT ON organization_address_write TO cas_organization;
GRANT SELECT, INSERT, UPDATE, DELETE ON organization_domain_claim TO cas_organization;
GRANT SELECT, INSERT ON organization_domain TO cas_organization;
GRANT UPDATE (digest, verified_until, next_check_at, check_token, billing_domain) ON organization_domain TO cas_organization;
GRANT SELECT, INSERT ON organization_recipient, organization_admin TO cas_organization;
GRANT UPDATE (recipient, invited_by, expires_at, accepted_at, revoked_at) ON organization_recipient TO cas_organization;
GRANT UPDATE (granted_at, revoked_at) ON organization_admin TO cas_organization;
GRANT INSERT ON organization_audit TO cas_organization;
GRANT SELECT (id, issuer, domain, scope, alias, share_amount, expires_at, revoked_at),
    INSERT (id, token_digest, issuer, domain, scope, alias, share_amount, expires_at),
    UPDATE (revoked_at) ON organization_automation_token TO cas_organization;
GRANT SELECT ON organization_automation_authorization, organization_settlement_event TO cas_organization_automation;
GRANT SELECT (pubkey, suspended_at) ON account TO cas_member;
GRANT SELECT (domain, name, owner, kind) ON address TO cas_member;
GRANT INSERT ON membership_alias TO cas_member;
GRANT SELECT, INSERT, UPDATE ON membership_term, membership_order TO cas_member;
GRANT SELECT, INSERT, UPDATE, DELETE ON membership_name_hold TO cas_member;
GRANT SELECT, INSERT, UPDATE ON membership_preferences, creator_overlay TO cas_member;
GRANT SELECT, INSERT ON creator_campaign TO cas_member;
GRANT SELECT ON creator_daily_totals TO cas_member;
GRANT SELECT (id, domain, campaign, owner, destination, share_amount, revoked_at, overflow_count),
    INSERT (id, domain, campaign, owner, destination, share_amount), UPDATE (revoked_at)
    ON creator_webhook_subscription TO cas_member;
GRANT SELECT ON creator_webhook_queue_summary TO cas_member;
GRANT SELECT ON creator_webhook_worker_targets TO cas_webhook;
GRANT SELECT ON creator_webhook_delivery TO cas_webhook;
GRANT UPDATE (attempts, next_attempt_at, lease_token, lease_until, outcome, finished_at)
    ON creator_webhook_delivery TO cas_webhook;

GRANT INSERT ON account TO cas_web;
GRANT SELECT (pubkey, suspended_at), UPDATE (created_at) ON account TO cas_web, cas_claimant;
GRANT INSERT ON address TO cas_web;
GRANT SELECT (owner, domain, name, active) ON address TO cas_web, cas_claimant;
GRANT SELECT (guest_since) ON address TO cas_web, cas_claimant;
GRANT SELECT (kind) ON address TO cas_web;
GRANT SELECT, INSERT, DELETE ON direct_cashu_consent TO cas_web;
GRANT UPDATE (route_version) ON direct_cashu_consent TO cas_web;
GRANT SELECT ON direct_cashu_route TO cas_web;
GRANT UPDATE (domain) ON address TO cas_claimant;
GRANT INSERT ON wallet_route TO cas_web;
GRANT SELECT (owner, domain, version, public_request) ON wallet_route TO cas_web;
GRANT SELECT (owner, domain, version, key_id, nonce, encrypted_request) ON wallet_route TO cas_claimant;
GRANT SELECT, INSERT, UPDATE ON public_profile TO cas_web;
GRANT SELECT, INSERT, UPDATE ON nutzap_preference TO cas_web;
GRANT SELECT, INSERT, UPDATE ON enrollment_challenge TO cas_web, cas_inbox, cas_member, cas_organization;

GRANT SELECT, INSERT, UPDATE ON personal_payment TO cas_claimant;
GRANT SELECT (operation, domain, paid_at) ON personal_payment TO cas_delivery, cas_signer;
GRANT SELECT (owner, name, zap_event, delivery_admitted_at) ON personal_payment TO cas_delivery;
GRANT SELECT ON owner_payment_inbox TO cas_inbox;
GRANT SELECT ON guest_automatic_inbox TO cas_inbox;
GRANT INSERT ON guest_automatic_permission TO cas_claimant;
GRANT SELECT, INSERT ON personal_issuance TO cas_claimant;
GRANT SELECT (operation) ON personal_issuance TO cas_inbox;
GRANT SELECT, INSERT, UPDATE ON personal_payment_job TO cas_claimant;
GRANT SELECT, UPDATE ON personal_payment_job TO cas_delivery, cas_signer;
GRANT INSERT ON personal_publication_input TO cas_claimant;
GRANT SELECT (operation, kind) ON personal_publication_input TO cas_claimant;
GRANT SELECT ON personal_publication_input TO cas_delivery, cas_signer, cas_inbox;
GRANT SELECT, INSERT, UPDATE ON personal_publication TO cas_delivery, cas_signer;
GRANT SELECT, INSERT, UPDATE ON personal_publication_relay TO cas_delivery, cas_signer;
GRANT DELETE ON personal_publication_relay TO cas_delivery;
GRANT SELECT ON personal_publication_relay TO cas_inbox;
GRANT SELECT, INSERT, UPDATE ON personal_delivery_observation TO cas_delivery;
GRANT SELECT (operation, state, refresh_after, next_observation_at),
    INSERT (operation, refresh_after, next_observation_at), UPDATE (refresh_after, next_observation_at)
    ON personal_delivery_observation TO cas_claimant;
GRANT SELECT ON personal_delivery_observation TO cas_inbox;
GRANT UPDATE (refresh_after, next_observation_at, last_user_refresh_at) ON personal_delivery_observation TO cas_inbox;
GRANT EXECUTE ON FUNCTION queue_verified_recovery_transport(uuid,text,bytea,bytea,bytea) TO cas_inbox;
GRANT SELECT, INSERT ON personal_delivery_history TO cas_delivery;

ALTER TABLE personal_payment_job ENABLE ROW LEVEL SECURITY;
ALTER TABLE personal_publication_input ENABLE ROW LEVEL SECURITY;
ALTER TABLE personal_publication ENABLE ROW LEVEL SECURITY;
ALTER TABLE personal_publication_relay ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS claimant_jobs ON personal_payment_job;
CREATE POLICY claimant_jobs ON personal_payment_job TO cas_claimant USING (true) WITH CHECK (true);
DROP POLICY IF EXISTS claimant_inputs ON personal_publication_input;
CREATE POLICY claimant_inputs ON personal_publication_input FOR INSERT TO cas_claimant WITH CHECK (true);
DROP POLICY IF EXISTS claimant_receipt_input_exists ON personal_publication_input;
CREATE POLICY claimant_receipt_input_exists ON personal_publication_input
    FOR SELECT TO cas_claimant USING (kind = 'zap_receipt');

-- The publisher roles can access only their own message kind.
DO $$
DECLARE
    entry record;
    table_name text;
BEGIN
    FOR entry IN SELECT * FROM (VALUES ('cas_delivery', 'private_delivery'), ('cas_signer', 'zap_receipt')) AS roles(role_name, publication_kind)
    LOOP
        FOREACH table_name IN ARRAY ARRAY['personal_payment_job','personal_publication_input','personal_publication','personal_publication_relay']
        LOOP
            EXECUTE format('DROP POLICY IF EXISTS %I ON %I', entry.role_name, table_name);
            EXECUTE format('CREATE POLICY %I ON %I TO %I USING (kind = %L) WITH CHECK (kind = %L)',
                           entry.role_name, table_name, entry.role_name, entry.publication_kind, entry.publication_kind);
        END LOOP;
    END LOOP;
END;
$$;

DROP POLICY IF EXISTS inbox_inputs ON personal_publication_input;
CREATE POLICY inbox_inputs ON personal_publication_input FOR SELECT TO cas_inbox USING (kind = 'private_delivery');
DROP POLICY IF EXISTS inbox_relays ON personal_publication_relay;
CREATE POLICY inbox_relays ON personal_publication_relay FOR SELECT TO cas_inbox USING (kind = 'private_delivery');
COMMIT;
