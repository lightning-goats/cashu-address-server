ALTER TABLE personal_payment
    ADD COLUMN next_poll_at timestamptz NOT NULL DEFAULT clock_timestamp();

CREATE INDEX personal_payment_due
    ON personal_payment (domain, next_poll_at, operation)
    WHERE invoice IS NOT NULL AND paid_at IS NULL;
