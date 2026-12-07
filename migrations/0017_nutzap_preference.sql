CREATE TABLE nutzap_preference (
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL CHECK (length(domain) BETWEEN 1 AND 253),
    revision bigint NOT NULL CHECK (revision > 0),
    event_id bytea NOT NULL CHECK (octet_length(event_id) = 32),
    event_time bigint NOT NULL CHECK (event_time > 0),
    capability jsonb CHECK (jsonb_typeof(capability) = 'object'),
    PRIMARY KEY (owner, domain)
);
