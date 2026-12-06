CREATE UNIQUE INDEX address_owner_binding ON address (domain, name, owner);

CREATE TABLE personal_payment (
    operation uuid PRIMARY KEY,
    domain text NOT NULL,
    name text NOT NULL,
    owner bytea NOT NULL,
    route_version bigint NOT NULL,
    mint text NOT NULL,
    amount_msat bigint NOT NULL CHECK (amount_msat BETWEEN 1000 AND 1000000000 AND amount_msat % 1000 = 0),
    keyset_id text NOT NULL CHECK (keyset_id ~ '^([a-f0-9]{16}|[a-f0-9]{66})$'),
    redemption_fee bigint NOT NULL CHECK (redemption_fee >= 0 AND redemption_fee < amount_msat / 1000),
    description_hash bytea NOT NULL CHECK (octet_length(description_hash) = 32),
    zap_event bytea CHECK (octet_length(zap_event) = 32),
    journal_key_id text NOT NULL CHECK (length(journal_key_id) BETWEEN 1 AND 64),
    journal_nonce bytea NOT NULL CHECK (octet_length(journal_nonce) = 12),
    encrypted_capsule bytea NOT NULL CHECK (octet_length(encrypted_capsule) BETWEEN 17 AND 65536),
    journal_digest bytea NOT NULL CHECK (octet_length(journal_digest) = 32),
    journal_confirmed_at timestamptz,
    quote_id text UNIQUE CHECK (length(quote_id) BETWEEN 1 AND 128),
    invoice text CHECK (length(invoice) BETWEEN 1 AND 8192),
    payment_hash bytea UNIQUE CHECK (octet_length(payment_hash) = 32),
    invoice_expires_at bigint CHECK (invoice_expires_at > 0),
    paid_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (domain, name, owner) REFERENCES address (domain, name, owner),
    FOREIGN KEY (owner, domain, route_version) REFERENCES wallet_route (owner, domain, version),
    UNIQUE (domain, zap_event),
    CHECK ((quote_id IS NULL) = (invoice IS NULL)
       AND (invoice IS NULL) = (payment_hash IS NULL)
       AND (invoice_expires_at IS NULL) = (invoice IS NULL)),
    CHECK (journal_confirmed_at IS NOT NULL OR invoice IS NULL),
    CHECK (invoice IS NOT NULL OR paid_at IS NULL)
);

CREATE TABLE personal_payment_job (
    operation uuid NOT NULL REFERENCES personal_payment (operation),
    kind text NOT NULL CHECK (kind IN ('issue', 'zap_receipt')),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (operation, kind)
);
