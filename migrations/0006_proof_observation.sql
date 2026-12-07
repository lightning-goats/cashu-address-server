ALTER TABLE personal_publication ADD COLUMN generation bigint NOT NULL DEFAULT 1 CHECK (generation > 0);

CREATE TABLE personal_delivery_observation (
    operation uuid PRIMARY KEY REFERENCES personal_payment (operation),
    state text NOT NULL DEFAULT 'unknown'
        CHECK (state IN ('unknown', 'unspent', 'pending', 'partially_spent', 'spent')),
    observed_at timestamptz,
    unspent_count integer CHECK (unspent_count >= 0),
    pending_count integer CHECK (pending_count >= 0),
    spent_count integer CHECK (spent_count >= 0),
    next_observation_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    refresh_after timestamptz NOT NULL DEFAULT clock_timestamp() + interval '4 days',
    check_token uuid,
    check_until timestamptz,
    CHECK ((check_token IS NULL) = (check_until IS NULL))
);

CREATE INDEX personal_delivery_observation_due
    ON personal_delivery_observation (next_observation_at, operation) WHERE state <> 'spent';

INSERT INTO personal_delivery_observation (operation, refresh_after)
    SELECT operation, created_at + interval '4 days' FROM personal_publication
    WHERE kind = 'private_delivery';

CREATE TABLE personal_delivery_history (
    operation uuid NOT NULL REFERENCES personal_payment (operation),
    generation bigint NOT NULL CHECK (generation > 0),
    event_id bytea NOT NULL UNIQUE CHECK (octet_length(event_id) = 32),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 131072),
    created_at timestamptz NOT NULL,
    relay_attempts jsonb NOT NULL,
    PRIMARY KEY (operation, generation)
);
