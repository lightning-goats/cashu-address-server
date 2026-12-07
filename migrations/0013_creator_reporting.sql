ALTER TABLE membership_term ADD COLUMN plan text NOT NULL DEFAULT 'member'
    CHECK (plan IN ('member', 'creator'));
ALTER TABLE membership_term DROP CONSTRAINT membership_term_pkey;
ALTER TABLE membership_term ADD PRIMARY KEY (owner, domain, plan);
ALTER TABLE membership_order ADD COLUMN plan text NOT NULL DEFAULT 'member'
    CHECK (plan IN ('member', 'creator'));

CREATE TABLE membership_preferences (
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL,
    renewal_reminders boolean NOT NULL DEFAULT false,
    creator_reports boolean NOT NULL DEFAULT false,
    PRIMARY KEY (owner, domain)
);

CREATE TABLE creator_campaign (
    domain text NOT NULL,
    name text NOT NULL,
    owner bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (domain, name),
    FOREIGN KEY (domain, name, owner) REFERENCES address (domain, name, owner)
);

CREATE INDEX creator_campaign_owner ON creator_campaign (owner, domain, name);
CREATE INDEX personal_payment_campaign_paid ON personal_payment (owner, domain, name, paid_at)
    WHERE paid_at IS NOT NULL;

CREATE VIEW creator_daily_totals AS
    SELECT c.owner, c.domain, c.name, (p.paid_at AT TIME ZONE 'UTC')::date AS day,
           count(*) AS paid_count, sum(p.amount_msat / 1000)::bigint AS received_sats,
           count(i.operation) AS issued_count,
           coalesce(sum(p.amount_msat / 1000 - p.redemption_fee)
             FILTER (WHERE i.operation IS NOT NULL), 0)::bigint AS issued_sats
    FROM creator_campaign c
    JOIN personal_payment p ON (p.owner, p.domain, p.name) = (c.owner, c.domain, c.name)
    LEFT JOIN personal_issuance i USING (operation)
    WHERE p.paid_at IS NOT NULL
    GROUP BY c.owner, c.domain, c.name, (p.paid_at AT TIME ZONE 'UTC')::date;

CREATE TABLE creator_overlay (
    id uuid PRIMARY KEY,
    token_digest bytea NOT NULL UNIQUE CHECK (octet_length(token_digest) = 32),
    domain text NOT NULL,
    name text NOT NULL,
    owner bytea NOT NULL REFERENCES account (pubkey),
    goal_sats bigint NOT NULL CHECK (goal_sats BETWEEN 1 AND 2100000000000000),
    start_day date NOT NULL,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    FOREIGN KEY (domain, name) REFERENCES creator_campaign (domain, name)
);

CREATE INDEX creator_overlay_owner ON creator_overlay (owner, domain, expires_at);

CREATE OR REPLACE VIEW payable_address AS
    SELECT a.domain, a.name, a.owner
    FROM address a
    LEFT JOIN creator_campaign c USING (domain, name)
    WHERE a.active AND (a.kind = 'free' OR
        (a.kind = 'alias' AND EXISTS (
            SELECT 1 FROM membership_term m WHERE m.owner = a.owner AND m.domain = a.domain
              AND m.grace_until > statement_timestamp()
              AND (c.name IS NULL OR m.plan = 'creator')
        )));
