CREATE INDEX organization_domain_claim_expiry ON organization_domain_claim (expires_at);

-- Bind table identities in the migrated schema before narrowing the execution search path.
CREATE FUNCTION cas_prune_expired_challenges()
RETURNS TABLE (signing_challenges bigint, domain_claims bigint)
LANGUAGE sql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
BEGIN ATOMIC
    WITH signing_batch AS (
        SELECT digest FROM enrollment_challenge
        WHERE expires_at <= statement_timestamp() - interval '24 hours'
        ORDER BY expires_at
        LIMIT 1000 FOR UPDATE SKIP LOCKED
    ), removed_signing AS (
        DELETE FROM enrollment_challenge AS challenge
        USING signing_batch AS batch
        WHERE challenge.digest = batch.digest
        RETURNING 1
    ), domain_batch AS (
        SELECT domain, owner FROM organization_domain_claim
        WHERE expires_at <= statement_timestamp() - interval '24 hours'
        ORDER BY expires_at
        LIMIT 1000 FOR UPDATE SKIP LOCKED
    ), removed_domains AS (
        DELETE FROM organization_domain_claim AS claim
        USING domain_batch AS batch
        WHERE (claim.domain, claim.owner) = (batch.domain, batch.owner)
        RETURNING 1
    )
    SELECT (SELECT count(*) FROM removed_signing), (SELECT count(*) FROM removed_domains);
END;

REVOKE ALL ON FUNCTION cas_prune_expired_challenges() FROM PUBLIC;
