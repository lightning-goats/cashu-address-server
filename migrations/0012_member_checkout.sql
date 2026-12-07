CREATE TABLE membership_term (
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL,
    active_until timestamptz NOT NULL,
    grace_until timestamptz NOT NULL CHECK (grace_until >= active_until),
    alias_limit integer NOT NULL CHECK (alias_limit BETWEEN 1 AND 10),
    PRIMARY KEY (owner, domain)
);

CREATE TABLE membership_order (
    operation uuid PRIMARY KEY,
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL,
    rail text NOT NULL CHECK (rail IN ('lightning', 'cashu')),
    amount_sat bigint NOT NULL CHECK (amount_sat BETWEEN 1 AND 1000000),
    term_seconds integer NOT NULL CHECK (term_seconds BETWEEN 86400 AND 31622400),
    grace_seconds integer NOT NULL CHECK (grace_seconds BETWEEN 0 AND 2592000),
    alias_limit integer NOT NULL CHECK (alias_limit BETWEEN 1 AND 10),
    requested_alias text,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_unix bigint NOT NULL,
    checkout_ref text CHECK (checkout_ref ~ '^[0-9a-f]{64}$'),
    checkout_payload text CHECK (octet_length(checkout_payload) BETWEEN 1 AND 8192),
    settlement_ref text CHECK (settlement_ref ~ '^[0-9a-f]{64}$'),
    settled_at timestamptz,
    granted_until timestamptz,
    alias_activated boolean NOT NULL DEFAULT false,
    next_check_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (rail, checkout_ref),
    UNIQUE (rail, settlement_ref),
    CHECK ((checkout_ref IS NULL) = (checkout_payload IS NULL)),
    CHECK ((settlement_ref IS NULL) = (granted_until IS NULL)),
    CHECK ((settlement_ref IS NULL) = (settled_at IS NULL)),
    CHECK (settlement_ref IS NULL OR checkout_ref IS NOT NULL)
);

CREATE INDEX membership_order_due ON membership_order (domain, next_check_at)
    WHERE checkout_ref IS NOT NULL AND settlement_ref IS NULL;
CREATE INDEX membership_order_owner ON membership_order (owner, domain, created_at DESC);

CREATE TABLE membership_name_hold (
    domain text NOT NULL,
    name text NOT NULL,
    operation uuid NOT NULL UNIQUE REFERENCES membership_order (operation),
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (domain, name)
);

CREATE VIEW payable_address AS
    SELECT a.domain, a.name, a.owner
    FROM address a
    WHERE a.active AND (a.kind = 'free' OR
        (a.kind = 'alias' AND EXISTS (
            SELECT 1 FROM membership_term m WHERE m.owner = a.owner AND m.domain = a.domain
              AND m.grace_until > statement_timestamp()
        )));

CREATE VIEW membership_alias AS
    SELECT domain, name, owner, kind FROM address
    WHERE kind = 'alias' AND name NOT LIKE 'npub1%'
    WITH CASCADED CHECK OPTION;
