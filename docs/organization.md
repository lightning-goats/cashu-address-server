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

## Prepaid Organization terms

Organization uses the separate membership merchant checkout. Its term runs
independently of Member and Creator. An Organization purchase starts or renews
only this term. Settings pin the fixed-sat price, period, grace and maximum
verified domains on each order. The Lightning description hash binds the
UTF-8 description “Cashu Address Organization {operation}”. Cashu orders
credit only after the merchant reports final same-mint redemption. The order
flow and member-facing disclosures are shared with the existing merchant
contract.

The owner needs an active Organization term to begin or rotate DNS proof,
grant an administrator, add a recipient, or create a token. An invited
recipient can accept during the owner's active term. Previously accepted names
can receive new payments during the paid grace period while DNS proof is
valid. After grace, the addresses stay assigned and the claimant continues
reconciliation for already-created invoices. Renewal restores eligibility if
the organization still has working DNS proof.

Older preview registrations have no billing origin after migration 0016.
They can resume after the original owner verifies proof again from the
intended primary origin under an active Organization term. The billing
origin and owner are then preserved for future renewals.

## Read-only automation

Use the primary control page to sign for an expiring bearer token. A domain
owner can issue a domain-status token. Each recipient can issue a settlement
token for their own accepted alias. The token permissions bind the billing
origin, domain, scope, and recipient alias where applicable. The server
displays the raw token on creation and keeps only a digest. The issuing
identity can list scopes and revoke its own tokens. A suspended issuer, a
revoked binding or an inactive Organization term closes the corresponding
access. The requested token lifetime is capped by the end of the active term.

- GET /api/v1/organization/automation/domain returns the version, exact
  verified domain and whether it is currently routable.
- GET /api/v1/organization/automation/settlements returns the version,
  events, next_after and more. Pass after=CURSOR to resume. Omitting it starts
  from the beginning. Each page has at most 50 events. Save next_after after
  committing the receiver's results.

Transmit the token as an Authorization Bearer header on HTTPS. Query strings
accept only the settlement cursor. An event contains an opaque ID, the
payment.settled type and its original settlement time. Amount is present
only when explicitly selected. The response omits payer, invoice, proof,
claim, and internal operation fields. Confirmed incoming Lightning
settlement is recorded in the same transaction that sets its paid state.
A private alias cursor advances in recording order, including when a
historical settlement is discovered later. Preserve stable event IDs and
recorded cursors in backups. When a restore loses newer cursor positions,
restart from the retained backup position and deduplicate by event ID.

The automation reader has its own native unit and database role. Flags for
sales and automation are independent and default to off. Stage the read-only
Unix socket on the primary origin. Tokens authorize reads of the exact
approved scope. Keep production sales gated until the merchant, scoped
network policy and peer TLS
acceptance are verified.
