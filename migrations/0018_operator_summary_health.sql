CREATE OR REPLACE VIEW cas_operator_summary AS
WITH sampled AS (
    SELECT statement_timestamp() AS at
), payment_totals AS (
    SELECT count(*) FILTER (WHERE p.journal_confirmed_at IS NULL) AS unconfirmed_journal_records,
           count(*) FILTER (WHERE p.invoice IS NOT NULL AND p.paid_at IS NULL) AS unpaid_invoices,
           coalesce(sum(p.amount_msat / 1000) FILTER (
               WHERE p.paid_at IS NOT NULL AND i.operation IS NULL
           ), 0) AS paid_unissued_sats,
           coalesce(sum(p.amount_msat / 1000 - p.redemption_fee) FILTER (
               WHERE i.operation IS NOT NULL AND j.finished_at IS NULL
           ), 0) AS issued_pending_publication_sats,
           floor(extract(epoch FROM max(i.created_at - p.paid_at))) AS max_issuance_delay_seconds,
           greatest(0, floor(extract(epoch FROM max(s.at - p.paid_at) FILTER (
               WHERE i.operation IS NULL
           )))) AS oldest_paid_unissued_seconds,
           greatest(0, floor(extract(epoch FROM max(s.at - p.next_poll_at) FILTER (
               WHERE p.invoice IS NOT NULL AND p.paid_at IS NULL
           )))) AS oldest_invoice_poll_lag_seconds,
           floor(extract(epoch FROM max(i.created_at - p.paid_at) FILTER (
               WHERE i.created_at > s.at - interval '1 hour'
           ))) AS max_issuance_delay_last_hour_seconds
    FROM personal_payment p CROSS JOIN sampled s
    LEFT JOIN personal_issuance i USING (operation)
    LEFT JOIN personal_payment_job j ON j.operation = p.operation AND j.kind = 'private_delivery'
), pending_jobs AS (
    SELECT jsonb_object_agg(kind, details) AS jobs
    FROM (
        SELECT kind, jsonb_build_object(
            'count', count(*),
            'oldest_seconds', greatest(0, floor(extract(epoch FROM max(s.at - created_at)))),
            'due_unleased', count(*) FILTER (WHERE next_attempt_at <= s.at AND (lease_until IS NULL OR lease_until <= s.at)),
            'expired_leases', count(*) FILTER (WHERE lease_until <= s.at),
            'retrying', count(*) FILTER (WHERE attempts > 1),
            'oldest_due_lag_seconds', greatest(0, floor(extract(epoch FROM max(s.at - next_attempt_at) FILTER (
                WHERE lease_until IS NULL OR lease_until <= s.at
            ))))
        ) AS details
        FROM personal_payment_job CROSS JOIN sampled s
        WHERE finished_at IS NULL
        GROUP BY kind
    ) job_counts
), proof_states AS (
    SELECT jsonb_object_agg(state, observations) AS counts
    FROM (
        SELECT state, count(*) AS observations
        FROM personal_delivery_observation
        GROUP BY state
    ) state_counts
), proof_lag AS (
    SELECT count(*) FILTER (WHERE o.observed_at IS NULL) AS never_observed,
           greatest(0, floor(extract(epoch FROM max(s.at - o.next_observation_at) FILTER (
               WHERE o.state <> 'spent'
           )))) AS oldest_due_lag_seconds
    FROM personal_delivery_observation o CROSS JOIN sampled s
), relay_totals AS (
    SELECT count(*) FILTER (WHERE acknowledged_at IS NOT NULL) AS acknowledged,
           count(*) FILTER (WHERE acknowledged_at IS NULL AND attempts > 0) AS retried,
           count(*) FILTER (WHERE acknowledged_at IS NULL AND attempts = 0) AS unattempted,
           count(*) FILTER (WHERE acknowledged_at > s.at - interval '1 hour') AS acknowledgments_last_hour
    FROM personal_publication_relay CROSS JOIN sampled s
), membership_health AS (
    SELECT count(*) FILTER (WHERE checkout_ref IS NOT NULL AND settlement_ref IS NULL) AS unreconciled_checkouts,
           count(*) FILTER (WHERE checkout_ref IS NOT NULL AND settlement_ref IS NULL
               AND expires_unix <= extract(epoch FROM s.at)) AS expired_unreconciled_checkouts,
           greatest(0, floor(extract(epoch FROM max(s.at - next_check_at) FILTER (
               WHERE checkout_ref IS NOT NULL AND settlement_ref IS NULL
           )))) AS oldest_due_lag_seconds
    FROM membership_order CROSS JOIN sampled s
)
SELECT jsonb_build_object(
    'schema_version', 2,
    'generated_at', sampled.at,
    'payments', to_jsonb(payment_totals),
    'pending_jobs', coalesce(pending_jobs.jobs, '{}'::jsonb),
    'proof_observations', coalesce(proof_states.counts, '{}'::jsonb),
    'proof_check_lag', to_jsonb(proof_lag),
    'relay_publications', to_jsonb(relay_totals),
    'membership_reconciliation', to_jsonb(membership_health),
    'database_bytes', pg_database_size(current_database())
) AS summary
FROM sampled CROSS JOIN payment_totals CROSS JOIN pending_jobs CROSS JOIN proof_states
    CROSS JOIN proof_lag CROSS JOIN relay_totals CROSS JOIN membership_health;
