-- Keep the existing inbox role/view grant. Expose only the alias and eligible
-- admission timestamp, without exposing zap data or widening base-table access.
CREATE OR REPLACE VIEW owner_payment_inbox AS
    SELECT p.operation, p.owner, p.domain, p.amount_msat, p.created_at,
           p.invoice IS NOT NULL AS invoice_recorded, p.paid_at IS NOT NULL AS paid,
           p.name,
           CASE WHEN p.invoice IS NOT NULL AND p.paid_at IS NOT NULL
                     AND p.zap_event IS NULL AND p.delivery_admitted_at IS NOT NULL
                     AND EXISTS (SELECT 1 FROM personal_issuance i WHERE i.operation = p.operation)
                THEN p.delivery_admitted_at END AS automatic_admitted_at
    FROM personal_payment p;
