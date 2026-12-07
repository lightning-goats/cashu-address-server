ALTER TABLE personal_delivery_observation
    ADD COLUMN recovery_target_nonce bytea CHECK (octet_length(recovery_target_nonce) = 12),
    ADD COLUMN recovery_target_ciphertext bytea CHECK (octet_length(recovery_target_ciphertext) BETWEEN 17 AND 17000),
    ADD CHECK ((recovery_target_nonce IS NULL) = (recovery_target_ciphertext IS NULL));

-- Resolve table identities when applying the migration, including isolated recovery schemas.
CREATE FUNCTION queue_verified_recovery_transport(
    payment_id uuid, payment_domain text, payment_owner bytea, cipher_nonce bytea, target_ciphertext bytea
) RETURNS boolean
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
BEGIN ATOMIC
    WITH target AS MATERIALIZED (
        SELECT s.operation FROM personal_delivery_observation s
        JOIN owner_payment_inbox p ON p.operation = s.operation
        WHERE p.operation = payment_id AND p.domain = payment_domain AND p.owner = payment_owner
          AND p.paid AND s.state <> 'spent' AND (s.last_user_refresh_at IS NULL
              OR s.last_user_refresh_at <= clock_timestamp() - interval '10 minutes')
          AND EXISTS (SELECT 1 FROM personal_publication_input i WHERE i.operation = s.operation AND i.kind = 'private_delivery')
        FOR UPDATE OF s
    ), idle AS MATERIALIZED (
        SELECT j.operation FROM personal_payment_job j JOIN target USING (operation)
        WHERE j.kind = 'private_delivery' AND (j.lease_until IS NULL OR j.lease_until <= clock_timestamp())
        FOR UPDATE OF j
    ), changed AS (
        UPDATE personal_delivery_observation s SET recovery_target_nonce = cipher_nonce,
            recovery_target_ciphertext = target_ciphertext, refresh_after = clock_timestamp(),
            next_observation_at = clock_timestamp(), last_user_refresh_at = clock_timestamp(),
            check_until = NULL, check_token = NULL
        FROM idle WHERE s.operation = idle.operation RETURNING s.operation
    ), fenced AS (
        UPDATE personal_payment_job j SET next_attempt_at = clock_timestamp() + interval '10 minutes'
        FROM changed WHERE j.operation = changed.operation AND j.kind = 'private_delivery'
        RETURNING j.operation
    )
    SELECT EXISTS (SELECT 1 FROM fenced);
END;
REVOKE ALL ON FUNCTION queue_verified_recovery_transport(uuid,text,bytea,bytea,bytea) FROM PUBLIC;
