-- Existing issuance from releases that created observations at first publication.
INSERT INTO personal_delivery_observation (operation, next_observation_at)
    SELECT i.operation, clock_timestamp() + interval '5 minutes'
    FROM personal_issuance i
    JOIN personal_publication_input p ON p.operation = i.operation AND p.kind = 'private_delivery'
    ON CONFLICT DO NOTHING;
