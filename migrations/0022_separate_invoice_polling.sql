ALTER TABLE personal_payment ADD COLUMN expired_poll_attempts smallint NOT NULL DEFAULT 0
    CHECK (expired_poll_attempts BETWEEN 0 AND 7);

CREATE INDEX personal_payment_unpaid_by_expiry
    ON personal_payment (domain, invoice_expires_at, next_poll_at, operation)
    WHERE invoice IS NOT NULL AND paid_at IS NULL;

CREATE VIEW cas_invoice_poll_lag AS
SELECT jsonb_build_object(
    'current', greatest(0, floor(extract(epoch FROM max(statement_timestamp() - next_poll_at)
        FILTER (WHERE invoice_expires_at > extract(epoch FROM statement_timestamp()))))),
    'expired', greatest(0, floor(extract(epoch FROM max(statement_timestamp() - next_poll_at)
        FILTER (WHERE invoice_expires_at <= extract(epoch FROM statement_timestamp())))))
) AS oldest_due_seconds
FROM personal_payment
WHERE invoice IS NOT NULL AND paid_at IS NULL;
