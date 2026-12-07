-- The claimant retirement command can inspect the encrypted handoff for an
-- open zap without reading delivery data or the publisher's envelopes.
CREATE VIEW cas_open_receipt_handoffs WITH (security_barrier = true) AS
SELECT i.operation, i.nonce, i.ciphertext
FROM personal_publication_input i
JOIN personal_payment p ON p.operation = i.operation
LEFT JOIN personal_payment_job j ON j.operation = i.operation AND j.kind = i.kind
WHERE i.kind = 'zap_receipt' AND p.zap_event IS NOT NULL
  AND (p.paid_at IS NULL OR j.finished_at IS NULL);
