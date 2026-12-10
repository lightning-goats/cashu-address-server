CREATE TABLE direct_cashu_consent (
    domain text NOT NULL,
    name text NOT NULL,
    owner bytea NOT NULL,
    route_version bigint NOT NULL,
    PRIMARY KEY (domain, name),
    FOREIGN KEY (domain, name, owner) REFERENCES address (domain, name, owner),
    FOREIGN KEY (owner, domain, route_version) REFERENCES wallet_route (owner, domain, version)
);

-- Expose encrypted route material to the web role only while this specific
-- address has consent for its current immutable route.
CREATE VIEW direct_cashu_route WITH (security_barrier = true) AS
    SELECT c.domain, c.name, c.owner, r.version, r.key_id, r.nonce, r.encrypted_request
    FROM direct_cashu_consent c
    JOIN address a USING (domain, name, owner)
    JOIN account u ON u.pubkey = c.owner
    JOIN LATERAL (
        SELECT version, key_id, nonce, encrypted_request
        FROM wallet_route
        WHERE (owner, domain) = (c.owner, c.domain)
        ORDER BY version DESC LIMIT 1
    ) r ON r.version = c.route_version
    WHERE a.kind = 'free' AND a.active AND u.suspended_at IS NULL
        AND NOT EXISTS (SELECT 1 FROM organization_routing_domain od WHERE od.domain = c.domain);
