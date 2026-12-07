CREATE VIEW cas_keyset_issuance_backlog AS
SELECT p.keyset_id,
       count(*) FILTER (WHERE p.invoice IS NULL) AS quotes_without_invoice,
       count(*) FILTER (WHERE p.invoice IS NOT NULL AND p.paid_at IS NULL) AS unpaid_invoices,
       count(*) FILTER (WHERE p.paid_at IS NOT NULL) AS paid_unissued,
       coalesce(sum(p.amount_msat / 1000) FILTER (WHERE p.paid_at IS NOT NULL), 0) AS paid_unissued_sats
FROM personal_payment p
WHERE NOT EXISTS (SELECT 1 FROM personal_issuance i WHERE i.operation = p.operation)
GROUP BY p.keyset_id;
