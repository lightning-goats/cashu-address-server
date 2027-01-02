-- No backfill. Only the admitting claimant can create this purpose-bound
-- envelope. Neither a paid row nor its manual proof input confers access.
ALTER TABLE personal_payment
    ADD COLUMN guest_auto_since bigint,
    ADD CONSTRAINT original_guest_auto CHECK (
        guest_auto_since IS NULL
        OR (guest_since IS NOT NULL
            AND guest_auto_since BETWEEN guest_since AND 253402300799
            AND guest_admitted_us >= guest_auto_since * 1000000
            AND zap_event IS NULL AND delivery_admitted_at IS NULL)
    );

CREATE FUNCTION preserve_guest_auto() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.guest_auto_since IS NOT NULL AND
           (NEW.restore_only OR NEW.invoice IS NOT NULL OR NEW.journal_confirmed_at IS NOT NULL) THEN
            RAISE EXCEPTION 'guest automatic access requires original admission';
        END IF;
    ELSIF OLD.guest_auto_since IS DISTINCT FROM NEW.guest_auto_since
       OR (OLD.guest_auto_since IS NOT NULL AND OLD.restore_only AND NOT NEW.restore_only) THEN
        RAISE EXCEPTION 'immutable guest automatic admission';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER immutable_guest_auto
    BEFORE INSERT OR UPDATE OF guest_auto_since, restore_only
    ON personal_payment FOR EACH ROW EXECUTE FUNCTION preserve_guest_auto();

-- The financial obligation and original policy are durable. Permission for
-- an unattended read must not return with pg_basebackup or WAL replay.
-- A crash or failover deliberately downgrades previous receipts to manual.
-- Exclude this table's data from logical backups. Never re-seed permissions.
CREATE UNLOGGED TABLE guest_automatic_permission (
    operation uuid PRIMARY KEY REFERENCES personal_payment (operation),
    guest_auto_nonce bytea NOT NULL CHECK (octet_length(guest_auto_nonce) = 12),
    -- Authenticated unit value (JSON null) plus the delivery envelope tag.
    guest_auto_seal bytea NOT NULL CHECK (octet_length(guest_auto_seal) = 20)
);

-- Keep the fixed pilot's projection, delivery job and relay fence separate.
-- A rotated route, suspension or replay removes a guest receipt from the
-- automatic surface without destroying manual access to the original.
CREATE VIEW guest_automatic_inbox AS
    SELECT p.operation, p.domain, p.name, p.owner, p.created_at, p.amount_msat,
           p.guest_since, p.guest_admitted_us, p.route_version,
           p.guest_auto_since, v.guest_auto_nonce, v.guest_auto_seal
    FROM personal_payment p
    JOIN guest_automatic_permission v USING (operation)
    JOIN address a USING (domain, name, owner)
    JOIN account k ON k.pubkey = p.owner
    WHERE p.guest_auto_since IS NOT NULL AND p.guest_since = a.guest_since
      AND a.kind = 'free' AND a.active AND k.suspended_at IS NULL
      AND NOT p.restore_only AND p.zap_event IS NULL AND p.delivery_admitted_at IS NULL
      AND p.journal_confirmed_at IS NOT NULL AND p.invoice IS NOT NULL AND p.paid_at IS NOT NULL
      AND EXISTS (SELECT 1 FROM personal_issuance i WHERE i.operation = p.operation)
      AND p.route_version = (SELECT max(r.version) FROM wallet_route r
                             WHERE r.owner = p.owner AND r.domain = p.domain);
