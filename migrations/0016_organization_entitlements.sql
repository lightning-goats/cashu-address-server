ALTER TABLE membership_term DROP CONSTRAINT membership_term_plan_check;
ALTER TABLE membership_term ADD CONSTRAINT membership_term_plan_check
    CHECK (plan IN ('member', 'creator', 'organization'));
ALTER TABLE membership_order DROP CONSTRAINT membership_order_plan_check;
ALTER TABLE membership_order ADD CONSTRAINT membership_order_plan_check
    CHECK (plan IN ('member', 'creator', 'organization'));

ALTER TABLE organization_domain ADD COLUMN billing_domain text;
ALTER TABLE organization_domain_claim ADD COLUMN billing_domain text;
ALTER TABLE organization_audit DROP CONSTRAINT organization_audit_action_check;
ALTER TABLE organization_audit ADD CONSTRAINT organization_audit_action_check CHECK (action IN (
    'proof_created', 'proof_verified', 'proof_lost', 'admin_granted', 'admin_revoked',
    'recipient_invited', 'recipient_accepted', 'recipient_revoked', 'token_created', 'token_revoked'
));

CREATE VIEW organization_subscription AS
    SELECT owner, domain AS billing_domain, active_until, grace_until, alias_limit AS domain_limit
    FROM membership_term WHERE plan = 'organization';

CREATE OR REPLACE VIEW organization_routing_domain AS
    SELECT d.domain, least(d.verified_until, coalesce(t.grace_until, 'epoch'::timestamptz)) AS verified_until,
           d.billing_domain
    FROM organization_domain d LEFT JOIN organization_subscription t
      ON (t.owner, t.billing_domain) = (d.owner, d.billing_domain);

CREATE OR REPLACE VIEW organization_recipient_binding AS
    SELECT r.domain, r.name, r.recipient
    FROM organization_recipient r JOIN organization_routing_domain d USING (domain)
    WHERE r.accepted_at IS NOT NULL AND r.revoked_at IS NULL AND d.verified_until > statement_timestamp();

CREATE TABLE organization_automation_token (
    id uuid PRIMARY KEY,
    token_digest bytea NOT NULL UNIQUE CHECK (octet_length(token_digest) = 32),
    issuer bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL REFERENCES organization_domain (domain),
    scope text NOT NULL CHECK (scope IN ('domain_status', 'settlements')),
    alias text,
    share_amount boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    FOREIGN KEY (domain, alias) REFERENCES organization_recipient (domain, name),
    CHECK ((scope = 'settlements') = (alias IS NOT NULL)),
    CHECK (scope = 'settlements' OR NOT share_amount)
);
CREATE INDEX organization_token_issuer ON organization_automation_token (issuer, expires_at);

CREATE VIEW organization_automation_authorization AS
    SELECT k.token_digest, d.billing_domain, k.domain, k.scope, k.alias, k.share_amount,
           least(d.verified_until, t.grace_until) > statement_timestamp() AS routable
    FROM organization_automation_token k
    JOIN organization_domain d USING (domain)
    JOIN organization_subscription t ON (t.owner, t.billing_domain) = (d.owner, d.billing_domain)
    JOIN account a ON a.pubkey = k.issuer
    LEFT JOIN organization_recipient r ON (r.domain, r.name, r.recipient) = (k.domain, k.alias, k.issuer)
    WHERE k.revoked_at IS NULL AND k.expires_at > statement_timestamp()
      AND t.active_until > statement_timestamp() AND a.suspended_at IS NULL
      AND ((k.scope = 'domain_status' AND k.issuer = d.owner)
        OR (k.scope = 'settlements' AND r.accepted_at IS NOT NULL AND r.revoked_at IS NULL));

CREATE TABLE organization_settlement_position (
    domain text NOT NULL,
    alias text NOT NULL,
    last_position bigint NOT NULL CHECK (last_position > 0),
    PRIMARY KEY (domain, alias)
);

CREATE TABLE organization_settlement_event (
    domain text NOT NULL,
    alias text NOT NULL,
    position bigint NOT NULL CHECK (position > 0),
    event_id text NOT NULL UNIQUE CHECK (event_id ~ '^[0-9a-f]{64}$'),
    settled_unix bigint NOT NULL,
    amount_sat bigint NOT NULL CHECK (amount_sat > 0),
    PRIMARY KEY (domain, alias, position),
    FOREIGN KEY (domain, alias) REFERENCES organization_recipient (domain, name)
);

CREATE FUNCTION record_organization_settlement() RETURNS trigger LANGUAGE plpgsql
SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    eligible boolean;
    position bigint;
    event_key text;
    recorded boolean;
BEGIN
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.organization_recipient
        WHERE domain=$1 AND name=$2 AND recipient=$3 AND accepted_at IS NOT NULL)', TG_TABLE_SCHEMA)
        INTO eligible USING NEW.domain, NEW.name, NEW.owner;
    IF NOT eligible THEN
        RETURN NEW;
    END IF;
    event_key := encode(sha256(convert_to(
        'cas-organization-settlement-v1:' || NEW.domain || ':' || NEW.operation::text, 'UTF8')), 'hex');
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.organization_settlement_event
        WHERE event_id=$1)', TG_TABLE_SCHEMA) INTO recorded USING event_key;
    IF recorded THEN
        RETURN NEW;
    END IF;
    -- Serialize the cursor within an alias until this payment transaction commits.
    EXECUTE format('INSERT INTO %I.organization_settlement_position (domain,alias,last_position)
       VALUES ($1,$2,1) ON CONFLICT (domain,alias) DO UPDATE
       SET last_position=organization_settlement_position.last_position+1 RETURNING last_position', TG_TABLE_SCHEMA)
       INTO position USING NEW.domain, NEW.name;
    EXECUTE format('INSERT INTO %I.organization_settlement_event
       (domain,alias,position,event_id,settled_unix,amount_sat) VALUES ($1,$2,$3,$4,$5,$6)', TG_TABLE_SCHEMA)
       USING NEW.domain, NEW.name, position, event_key, floor(extract(epoch FROM NEW.paid_at))::bigint, NEW.amount_msat / 1000;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION record_organization_settlement() FROM PUBLIC;

CREATE TRIGGER organization_automation_settlement
    AFTER UPDATE OF paid_at ON personal_payment FOR EACH ROW
    WHEN (OLD.paid_at IS NULL AND NEW.paid_at IS NOT NULL)
    EXECUTE FUNCTION record_organization_settlement();
