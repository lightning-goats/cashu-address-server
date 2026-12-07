CREATE TABLE organization_domain_claim (
    domain text NOT NULL,
    owner bytea NOT NULL REFERENCES account (pubkey),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (domain, owner)
);
CREATE INDEX organization_domain_claim_owner ON organization_domain_claim (owner, expires_at);

CREATE TABLE organization_domain (
    domain text PRIMARY KEY,
    owner bytea NOT NULL REFERENCES account (pubkey),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    verified_until timestamptz NOT NULL,
    next_check_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    check_token uuid
);

CREATE INDEX organization_domain_checked ON organization_domain (next_check_at);

CREATE TABLE organization_admin (
    domain text NOT NULL REFERENCES organization_domain (domain),
    identity bytea NOT NULL REFERENCES account (pubkey),
    granted_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    revoked_at timestamptz,
    PRIMARY KEY (domain, identity)
);

CREATE TABLE organization_recipient (
    domain text NOT NULL REFERENCES organization_domain (domain),
    name text NOT NULL,
    recipient bytea NOT NULL REFERENCES account (pubkey),
    invited_by bytea NOT NULL REFERENCES account (pubkey),
    expires_at timestamptz NOT NULL,
    accepted_at timestamptz,
    revoked_at timestamptz,
    PRIMARY KEY (domain, name)
);

CREATE INDEX organization_recipient_identity ON organization_recipient (domain, recipient, name);

CREATE TABLE organization_audit (
    id uuid PRIMARY KEY,
    domain text NOT NULL,
    actor bytea REFERENCES account (pubkey),
    action text NOT NULL CHECK (action IN (
        'proof_created', 'proof_verified', 'proof_lost', 'admin_granted', 'admin_revoked',
        'recipient_invited', 'recipient_accepted', 'recipient_revoked'
    )),
    name text,
    subject bytea REFERENCES account (pubkey),
    recorded_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX organization_audit_domain ON organization_audit (domain, recorded_at DESC);

CREATE FUNCTION preserve_organization_recipient() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'organization recipient history cannot be deleted';
    END IF;
    IF (NEW.domain, NEW.name) IS DISTINCT FROM (OLD.domain, OLD.name)
       OR (OLD.accepted_at IS NOT NULL AND
          (NEW.recipient, NEW.accepted_at) IS DISTINCT FROM (OLD.recipient, OLD.accepted_at))
       OR (OLD.accepted_at IS NOT NULL AND OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS NULL) THEN
        RAISE EXCEPTION 'organization recipient history cannot be reassigned';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER organization_immutable_accepted_recipient BEFORE UPDATE OR DELETE ON organization_recipient
    FOR EACH ROW EXECUTE FUNCTION preserve_organization_recipient();

CREATE VIEW organization_routing_domain AS
    SELECT domain, verified_until FROM organization_domain;

CREATE VIEW organization_recipient_binding AS
    SELECT r.domain, r.name, r.recipient
    FROM organization_recipient r JOIN organization_domain d USING (domain)
    WHERE r.accepted_at IS NOT NULL AND r.revoked_at IS NULL AND d.verified_until > statement_timestamp();

CREATE VIEW organization_address_write AS
    SELECT a.domain, a.name, a.owner, a.kind FROM address a
    WHERE a.kind = 'alias' AND EXISTS (
        SELECT 1 FROM organization_recipient_binding r
        WHERE (r.domain, r.name, r.recipient) = (a.domain, a.name, a.owner)
    )
    WITH CASCADED CHECK OPTION;

CREATE OR REPLACE VIEW payable_address AS
    SELECT a.domain, a.name, a.owner
    FROM address a
    LEFT JOIN creator_campaign c USING (domain, name)
    LEFT JOIN organization_routing_domain od USING (domain)
    WHERE a.active AND (
        (od.domain IS NOT NULL AND a.kind = 'alias' AND EXISTS (
            SELECT 1 FROM organization_recipient_binding r
            WHERE (r.domain, r.name, r.recipient) = (a.domain, a.name, a.owner)
        ))
        OR (od.domain IS NULL AND (a.kind = 'free' OR
            (a.kind = 'alias' AND EXISTS (
                SELECT 1 FROM membership_term m WHERE m.owner = a.owner AND m.domain = a.domain
                  AND m.grace_until > statement_timestamp()
                  AND (c.name IS NULL OR m.plan = 'creator')
            ))))
    );
