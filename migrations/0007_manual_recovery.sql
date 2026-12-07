ALTER TABLE personal_delivery_observation ADD COLUMN last_user_refresh_at timestamptz;
CREATE INDEX personal_payment_inbox ON personal_payment (domain, owner, created_at DESC, operation DESC);
