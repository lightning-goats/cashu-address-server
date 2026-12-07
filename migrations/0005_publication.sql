CREATE TABLE personal_publication_input (
    operation uuid NOT NULL,
    kind text NOT NULL,
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 131072),
    PRIMARY KEY (operation, kind),
    FOREIGN KEY (operation, kind) REFERENCES personal_payment_job (operation, kind),
    CHECK (kind IN ('private_delivery', 'zap_receipt'))
);

CREATE TABLE personal_publication (
    operation uuid NOT NULL,
    kind text NOT NULL,
    event_id bytea NOT NULL UNIQUE CHECK (octet_length(event_id) = 32),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 131072),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (operation, kind),
    FOREIGN KEY (operation, kind) REFERENCES personal_publication_input (operation, kind)
);

CREATE TABLE personal_publication_relay (
    operation uuid NOT NULL,
    kind text NOT NULL,
    relay text NOT NULL CHECK (octet_length(relay) BETWEEN 1 AND 2048),
    attempts bigint NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    last_attempt_at timestamptz,
    acknowledged_at timestamptz,
    PRIMARY KEY (operation, kind, relay),
    FOREIGN KEY (operation, kind) REFERENCES personal_publication (operation, kind)
);
