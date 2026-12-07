-- Receipt handoffs are committed with the invoice. A publication job begins
-- only when the mint confirms payment.
ALTER TABLE personal_publication_input
    DROP CONSTRAINT personal_publication_input_operation_kind_fkey,
    ADD FOREIGN KEY (operation) REFERENCES personal_payment (operation);

CREATE VIEW cas_receipt_handoff_health AS
SELECT count(*) AS paid_zaps_missing_handoff
FROM personal_payment_job j
JOIN personal_payment p ON p.operation = j.operation
WHERE j.kind = 'zap_receipt' AND j.finished_at IS NULL AND p.paid_at IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM personal_publication_input i
      WHERE i.operation = j.operation AND i.kind = j.kind);
