CREATE TABLE creator_webhook_subscription (
    id uuid PRIMARY KEY,
    domain text NOT NULL,
    campaign text NOT NULL,
    owner bytea NOT NULL REFERENCES account (pubkey),
    destination text NOT NULL CHECK (octet_length(destination) BETWEEN 1 AND 1024),
    share_amount boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    revoked_at timestamptz,
    overflow_count bigint NOT NULL DEFAULT 0 CHECK (overflow_count >= 0),
    FOREIGN KEY (domain, campaign) REFERENCES creator_campaign (domain, name)
);

CREATE UNIQUE INDEX creator_webhook_one_live
    ON creator_webhook_subscription (domain, campaign) WHERE revoked_at IS NULL;

CREATE TABLE creator_webhook_delivery (
    event_id text PRIMARY KEY CHECK (event_id ~ '^[0-9a-f]{64}$'),
    subscription uuid NOT NULL REFERENCES creator_webhook_subscription (id),
    body text NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 2048),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 8),
    next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    lease_token uuid,
    lease_until timestamptz,
    outcome text CHECK (outcome IN ('delivered', 'exhausted', 'revoked')),
    finished_at timestamptz,
    CHECK ((lease_token IS NULL) = (lease_until IS NULL)),
    CHECK ((outcome IS NULL) = (finished_at IS NULL)),
    CHECK (outcome IS NULL OR lease_token IS NULL)
);

CREATE INDEX creator_webhook_delivery_ready
    ON creator_webhook_delivery (next_attempt_at, event_id) WHERE outcome IS NULL;
CREATE INDEX creator_webhook_delivery_subscription ON creator_webhook_delivery (subscription, outcome);

-- The migration owner's CAS schema is the only schema required by the trigger.
CREATE FUNCTION enqueue_creator_webhook() RETURNS trigger LANGUAGE plpgsql
SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    target record;
    event_key text;
    event_body jsonb;
    recorded boolean;
    queued bigint;
BEGIN
    EXECUTE format('SELECT s.id, s.share_amount
    FROM %1$I.creator_webhook_subscription s
    JOIN %1$I.creator_campaign c
      ON (c.domain, c.name, c.owner) = (s.domain, s.campaign, s.owner)
    JOIN %1$I.membership_term m ON (m.owner, m.domain) = (s.owner, s.domain)
    JOIN %1$I.account a ON a.pubkey = s.owner
    WHERE (s.owner, s.domain, s.campaign) = ($1, $2, $3)
      AND s.revoked_at IS NULL
      AND date_trunc(''second'', s.created_at) <= $4
      AND m.plan = ''creator'' AND m.active_until > statement_timestamp()
      AND a.suspended_at IS NULL
    FOR UPDATE OF s', TG_TABLE_SCHEMA)
    INTO target USING NEW.owner, NEW.domain, NEW.name, NEW.paid_at;
    IF target.id IS NULL THEN
        RETURN NEW;
    END IF;

    event_key := encode(sha256(convert_to('cas-creator-settled-v1:'
        || target.id::text || ':' || NEW.operation::text, 'UTF8')), 'hex');
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.creator_webhook_delivery WHERE event_id = $1)', TG_TABLE_SCHEMA)
       INTO recorded USING event_key;
    IF recorded THEN
        RETURN NEW;
    END IF;
    EXECUTE format('SELECT count(*) FROM %I.creator_webhook_delivery
        WHERE subscription = $1 AND outcome IS NULL', TG_TABLE_SCHEMA) INTO queued USING target.id;
    IF queued >= 1000 THEN
        EXECUTE format('UPDATE %I.creator_webhook_subscription
          SET overflow_count = overflow_count + 1 WHERE id = $1
            AND overflow_count < 9223372036854775807', TG_TABLE_SCHEMA) USING target.id;
        RETURN NEW;
    END IF;

    event_body := jsonb_build_object('id', event_key, 'version', 1, 'type', 'payment.settled',
        'settled_unix', floor(extract(epoch FROM NEW.paid_at))::bigint);
    IF target.share_amount THEN
        event_body := event_body || jsonb_build_object('amount_sat', NEW.amount_msat / 1000);
    END IF;
    EXECUTE format('INSERT INTO %I.creator_webhook_delivery (event_id, subscription, body)
        VALUES ($1, $2, $3) ON CONFLICT DO NOTHING', TG_TABLE_SCHEMA)
        USING event_key, target.id, event_body::text;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION enqueue_creator_webhook() FROM PUBLIC;

CREATE TRIGGER creator_webhook_on_settlement
    AFTER UPDATE OF paid_at ON personal_payment FOR EACH ROW
    WHEN (OLD.paid_at IS NULL AND NEW.paid_at IS NOT NULL)
    EXECUTE FUNCTION enqueue_creator_webhook();

CREATE VIEW creator_webhook_queue_summary AS
    SELECT subscription, count(*) FILTER (WHERE outcome IS NULL) AS pending,
           count(*) FILTER (WHERE outcome = 'delivered') AS delivered,
           count(*) FILTER (WHERE outcome = 'exhausted') AS exhausted
    FROM creator_webhook_delivery GROUP BY subscription;

CREATE VIEW creator_webhook_worker_targets AS
    SELECT s.id, s.destination
    FROM creator_webhook_subscription s
    JOIN membership_term m ON (m.owner, m.domain) = (s.owner, s.domain)
    JOIN account a ON a.pubkey = s.owner
    WHERE s.revoked_at IS NULL AND a.suspended_at IS NULL
      AND m.plan = 'creator' AND m.active_until > statement_timestamp();

CREATE FUNCTION revoke_creator_webhook_queue() RETURNS trigger LANGUAGE plpgsql
SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    EXECUTE format('UPDATE %I.creator_webhook_delivery
        SET outcome = ''revoked'', finished_at = statement_timestamp(), lease_token = NULL, lease_until = NULL
        WHERE subscription = $1 AND outcome IS NULL', TG_TABLE_SCHEMA) USING NEW.id;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION revoke_creator_webhook_queue() FROM PUBLIC;

CREATE TRIGGER creator_webhook_on_revocation
    AFTER UPDATE OF revoked_at ON creator_webhook_subscription FOR EACH ROW
    WHEN (OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL)
    EXECUTE FUNCTION revoke_creator_webhook_queue();
