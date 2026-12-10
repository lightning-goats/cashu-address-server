-- Stamp only original admissions in the claimant. Existing rows and
-- journal reconstructions have no automatic-delivery admission timestamp.
ALTER TABLE personal_payment ADD COLUMN delivery_admitted_at timestamptz;
