-- Dedicated CAS database only. Run with psql in the maintenance database.
\set ON_ERROR_STOP on
SELECT format('CREATE ROLE %I LOGIN', role)
FROM unnest(ARRAY['cas_migrate','cas_web','cas_claimant','cas_inbox','cas_delivery','cas_signer','cas_metrics','cas_member','cas_webhook','cas_organization','cas_organization_automation','cas_cleanup']) AS role
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role)
\gexec

SELECT 'CREATE DATABASE cashu_address OWNER cas_migrate'
WHERE NOT EXISTS (SELECT 1 FROM pg_database WHERE datname = 'cashu_address')
\gexec

REVOKE CONNECT ON DATABASE cashu_address FROM PUBLIC;
GRANT CONNECT ON DATABASE cashu_address TO cas_migrate, cas_web, cas_claimant, cas_inbox, cas_delivery, cas_signer, cas_metrics, cas_member, cas_webhook, cas_organization, cas_organization_automation;
GRANT CONNECT ON DATABASE cashu_address TO cas_cleanup;
