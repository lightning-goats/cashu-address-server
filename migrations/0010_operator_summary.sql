CREATE VIEW cas_operator_summary AS
WITH payment_totals AS (
    SELECT count(*) FILTER (WHERE p.journal_confirmed_at IS NULL) AS unconfirmed_journal_records,
           count(*) FILTER (WHERE p.invoice IS NOT NULL AND p.paid_at IS NULL) AS unpaid_invoices,
           coalesce(sum(p.amount_msat / 1000) FILTER (
               WHERE p.paid_at IS NOT NULL AND i.operation IS NULL
           ), 0) AS paid_unissued_sats,
           coalesce(sum(p.amount_msat / 1000 - p.redemption_fee) FILTER (
               WHERE i.operation IS NOT NULL AND j.finished_at IS NULL
           ), 0) AS issued_pending_publication_sats,
           floor(extract(epoch FROM max(i.created_at - p.paid_at))) AS max_issuance_delay_seconds
    FROM personal_payment p
    LEFT JOIN personal_issuance i USING (operation)
    LEFT JOIN personal_payment_job j ON j.operation = p.operation AND j.kind = 'private_delivery'
), pending_jobs AS (
    SELECT jsonb_object_agg(kind, details) AS jobs
    FROM (
        SELECT kind, jsonb_build_object(
            'count', count(*),
            'oldest_seconds', greatest(0, floor(extract(epoch FROM statement_timestamp() - min(created_at))))
        ) AS details
        FROM personal_payment_job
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
), relay_totals AS (
    SELECT count(*) FILTER (WHERE acknowledged_at IS NOT NULL) AS acknowledged,
           count(*) FILTER (WHERE acknowledged_at IS NULL AND attempts > 0) AS retried,
           count(*) FILTER (WHERE acknowledged_at IS NULL AND attempts = 0) AS unattempted
    FROM personal_publication_relay
)
SELECT jsonb_build_object(
    'schema_version', 1,
    'generated_at', statement_timestamp(),
    'payments', to_jsonb(payment_totals),
    'pending_jobs', coalesce(pending_jobs.jobs, '{}'::jsonb),
    'proof_observations', coalesce(proof_states.counts, '{}'::jsonb),
    'relay_publications', to_jsonb(relay_totals),
    'database_bytes', pg_database_size(current_database())
) AS summary
FROM payment_totals CROSS JOIN pending_jobs CROSS JOIN proof_states CROSS JOIN relay_totals;
