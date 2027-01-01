-- 0029 and 0030 were used by unrelated private rehearsal trees. Never
-- relabel those databases or derive eligibility from their projections.
-- A recovered manual entitlement must never set delivery_admitted_at.
ALTER TABLE address ADD COLUMN guest_since bigint CHECK (
    guest_since IS NULL OR (kind = 'free' AND guest_since BETWEEN 1 AND 253402300799)
);
CREATE UNIQUE INDEX one_manual_guest_per_domain ON address (domain)
    WHERE guest_since IS NOT NULL;

-- Fence an older claimant even if it was started without the invitation
-- settings. An existing address cannot be reclassified as a guest.
CREATE FUNCTION preserve_guest_since() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.guest_since IS DISTINCT FROM OLD.guest_since THEN
        RAISE EXCEPTION 'immutable guest policy';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER immutable_guest_since BEFORE UPDATE OF guest_since ON address
    FOR EACH ROW EXECUTE FUNCTION preserve_guest_since();

ALTER TABLE personal_payment
    ADD COLUMN guest_admitted_us bigint,
    ADD COLUMN guest_since bigint,
    ADD CONSTRAINT guest_admission_pair CHECK (
        (guest_admitted_us IS NULL AND guest_since IS NULL)
        OR (guest_admitted_us IS NOT NULL AND guest_since IS NOT NULL
            AND guest_since BETWEEN 1 AND 253402300799
            AND guest_admitted_us BETWEEN guest_since * 1000000 AND 253402300799999999
            AND delivery_admitted_at IS NULL)
    );

CREATE FUNCTION check_guest_admission() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    cutoff bigint;
BEGIN
    SELECT guest_since INTO cutoff FROM public.address
      WHERE (domain, name, owner) = (NEW.domain, NEW.name, NEW.owner);
    IF NEW.guest_since IS DISTINCT FROM cutoff
       OR (TG_OP = 'UPDATE' AND
           (OLD.guest_since, OLD.guest_admitted_us) IS DISTINCT FROM
           (NEW.guest_since, NEW.guest_admitted_us)) THEN
        RAISE EXCEPTION 'guest admission mismatch';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER consistent_guest_admission
    BEFORE INSERT OR UPDATE OF domain, name, owner, guest_since, guest_admitted_us ON personal_payment
    FOR EACH ROW EXECUTE FUNCTION check_guest_admission();

-- Preserve the existing automatic projection and view grant. The guest
-- projection is deliberately unusable as an automatic delivery timestamp.
CREATE OR REPLACE VIEW owner_payment_inbox AS
    SELECT p.operation, p.owner, p.domain, p.amount_msat, p.created_at,
           p.invoice IS NOT NULL AS invoice_recorded, p.paid_at IS NOT NULL AS paid,
           p.name,
           CASE WHEN p.invoice IS NOT NULL AND p.paid_at IS NOT NULL
                     AND p.zap_event IS NULL AND p.delivery_admitted_at IS NOT NULL
                     AND EXISTS (SELECT 1 FROM personal_issuance i WHERE i.operation = p.operation)
                THEN p.delivery_admitted_at END AS automatic_admitted_at,
           p.guest_since, p.guest_admitted_us,
           CASE WHEN p.guest_since IS NOT NULL THEN p.route_version END AS guest_route_version
    FROM personal_payment p;
