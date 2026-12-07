ALTER TABLE personal_payment_job
    ADD COLUMN next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    ADD COLUMN lease_token uuid,
    ADD COLUMN lease_until timestamptz,
    ADD COLUMN attempts bigint NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    ADD COLUMN finished_at timestamptz,
    ADD CHECK ((lease_token IS NULL) = (lease_until IS NULL)),
    ADD CHECK (finished_at IS NULL OR lease_token IS NULL);

CREATE INDEX personal_payment_job_ready
    ON personal_payment_job (kind, next_attempt_at, operation) WHERE finished_at IS NULL;

ALTER TABLE personal_payment_job DROP CONSTRAINT personal_payment_job_kind_check;
ALTER TABLE personal_payment_job ADD CHECK (kind IN ('issue', 'zap_receipt', 'private_delivery'));

CREATE TABLE personal_issuance (
    operation uuid PRIMARY KEY REFERENCES personal_payment (operation),
    key_id text NOT NULL CHECK (length(key_id) BETWEEN 1 AND 64),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    encrypted_proofs bytea NOT NULL CHECK (octet_length(encrypted_proofs) BETWEEN 17 AND 65536),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
