CREATE VIEW owner_payment_inbox AS
    SELECT operation, owner, domain, amount_msat, created_at,
           invoice IS NOT NULL AS invoice_recorded, paid_at IS NOT NULL AS paid
    FROM personal_payment;
