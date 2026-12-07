# Organization domain preview

The Organization control page lives on the primary CAS origin. It is
disabled by default. The owner signs to create a DNS TXT challenge for a
custom domain, publishes it at the displayed name, then signs to verify it.
TXT contents are public DNS data. The controller stores the digest and queries
only the configured trusted DNS-over-HTTPS resolver. It checks the exact TXT
record name and declines aliases through a different DNS record name.

The initial proof expires after 24 hours. A verified domain has a six-minute
routing lease and a recheck is due after one minute. A definitive absent or
different proof invalidates routing when seen. Resolver errors leave the old
deadline in place. DNS caches can delay observation of a change. Use a short
DNS TTL appropriate to the staged deployment. If the proof lease expires,
fresh payment routes and NIP-05 publication stop for the custom domain.

## People and permissions

The owner can delegate and revoke administrators. Administrators can invite
an enrolled Nostr account to an address and revoke its future receipt path.
Domain ownership and delegation stay with the owner. Administrators have no
wallet encryption keys, payment claims, proofs or signing credentials.

The intended recipient signs to accept the exact name. Once HTTPS has been
provisioned, the recipient opens the custom origin's setup page and signs a
separate wallet binding using their own Nostr identity. A later wallet rotation
uses their own signature and applies to future payments. An administrator
cannot reassign an accepted name. Each payment reference retains its original
domain, recipient and wallet route version independently of later revocation
or DNS expiry.

Control changes and observed proof loss append to the private audit trail.
The trail contains actor and operation metadata. TXT contents, wallet
requests and payment material stay in their existing storage boundaries.

## Stage verified domains

Run organization-manifest with the control service configuration to export
currently verified domains and expiration times. The manifest is an operator
artifact, not the public edge registry. Render one reviewed vhost using
deploy/ingress/render-organization.py. An expired manifest row is refused.
Its web socket path is /run/cas-org-web-KEY/http.sock, where KEY is the first
20 lowercase SHA-256 hex characters of the exact domain. Keep the primary CAS
and legacy vhosts in their existing paths.

Provision a per-domain web and claimant instance with CAS_ORIGIN set to the
exact HTTPS origin and CAS_ORGANIZATION_ORIGIN=yes. Use unique restricted Unix
sockets and a scoped admission pause file for each instance. The templates for
the existing web, claimant, inbox, delivery and signer roles are the base
units. Size and supervise each instance when staging. The application consults
the renewable database lease during routing even after the vhost is installed.

Provision and renew the certificate through the host owner's existing TLS
workflow, then validate the rendered config and matched peers before activating
the custom vhost. The template expects a certificate and private key under
the requested certificate root. It uses the existing ingress rate zones,
validates the HTTPS authority and sends canonical Host and scheme headers to
the dedicated Unix socket. It preserves raw callbacks and offers no legacy
fallback for a custom domain.

DNS loss does not cancel or redirect already-issued invoices. Retain the
domain-scoped claimant reconciliation and protected state so those payments
can settle and deliver. Moving a public domain does not move the wallet
bindings. If the old hostname can no longer be trusted, stop exposure at that
hostname and use the protected recovery and evidence workflow until an
operator-approved canonical recovery origin is available.

This preview covers domain proofs, delegation, and routes. Keep Organization
sales gated while the paid Organization entitlement flow, scoped automation
API, and real peer TLS and outage acceptance remain open.
