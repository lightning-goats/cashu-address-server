CREATE TABLE account (
    pubkey bytea PRIMARY KEY CHECK (octet_length(pubkey) = 32),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    suspended_at timestamptz
);

CREATE TABLE address (
    domain text NOT NULL CHECK (
        length(domain) <= 253 AND domain ~ '^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$'
    ),
    name text NOT NULL CHECK (
        length(name) <= 63 AND name ~ '^[a-z0-9]([a-z0-9_-]*[a-z0-9])?$'
    ),
    owner bytea REFERENCES account (pubkey),
    kind text NOT NULL CHECK (kind IN ('reserved', 'free', 'alias')),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (domain, name),
    CHECK ((kind = 'reserved') = (owner IS NULL))
);

CREATE UNIQUE INDEX one_free_address
    ON address (owner, domain) WHERE kind = 'free';

CREATE FUNCTION enforce_address_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'financial address history cannot be deleted';
    END IF;
    IF (NEW.domain, NEW.name, NEW.owner, NEW.kind)
        IS DISTINCT FROM (OLD.domain, OLD.name, OLD.owner, OLD.kind) THEN
        RAISE EXCEPTION 'financial address ownership cannot be reassigned';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER preserve_address_history BEFORE UPDATE OR DELETE ON address
    FOR EACH ROW EXECUTE FUNCTION enforce_address_history();

CREATE TABLE wallet_route (
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL CHECK (
        length(domain) <= 253 AND domain ~ '^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$'
    ),
    version bigint NOT NULL CHECK (version > 0),
    key_id text NOT NULL CHECK (length(key_id) BETWEEN 1 AND 64),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    encrypted_request bytea NOT NULL CHECK (octet_length(encrypted_request) BETWEEN 17 AND 8208),
    public_request text CHECK (octet_length(public_request) <= 8192),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (owner, domain, version)
);

CREATE FUNCTION enforce_wallet_route_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'wallet route versions are immutable';
END;
$$;

CREATE TRIGGER preserve_wallet_route_history BEFORE UPDATE OR DELETE ON wallet_route
    FOR EACH ROW EXECUTE FUNCTION enforce_wallet_route_history();

CREATE TABLE enrollment_challenge (
    digest bytea PRIMARY KEY CHECK (octet_length(digest) = 32),
    domain text NOT NULL CHECK (
        length(domain) <= 253 AND domain ~ '^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$'
    ),
    expires_at timestamptz NOT NULL,
    consumed_at timestamptz
);
CREATE INDEX enrollment_challenge_expiry ON enrollment_challenge (expires_at);
