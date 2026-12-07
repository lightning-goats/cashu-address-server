# Creator settlement webhooks

A Creator owner can subscribe one HTTPS endpoint per campaign. Save or revoke a
subscription through the signed membership page or API. Choose a hostname in
the deployment's exact allowlist. The webhook records a confirmed CAS Lightning
settlement. Wallet-to-wallet Cashu and membership purchases fall outside this
event stream. A receiver sees settlement only. Issuance, delivery and wallet
redemption have separate meaning.

The default event contains its opaque ID, schema version, type and settlement
time. The optional amount field requires explicit consent at subscription.
Changing the destination or amount setting retires the previous subscription
and its queued messages. Identical settings reuse the current subscription.
Expiry, suspension or revocation stops delivery eligibility. A request already
in flight may arrive after revocation.

## Authenticate an event

The method is POST with application/json. The body is the exact serialized
UTF-8 event. For schema version 1 the body fields are id, version,
type set to payment.settled, settled_unix, and optionally amount_sat.

- Idempotency-Key carries the same opaque lowercase hex ID as the body.
- X-CAS-Webhook-Key is the lowercase hex SHA-256 of the raw Ed25519 public key.
- X-CAS-Webhook-Timestamp is the request signing time in Unix seconds.
- X-CAS-Webhook-Signature is the unpadded base64url Ed25519 signature.

Verify the signature over ASCII CAS-Webhook-V1, one LF, the event ID, one LF,
the decimal request timestamp, one LF, and the exact HTTP body bytes. Pin the
signer's public key by key ID through the operator's trusted channel. Verify
that the body ID matches the idempotency header and require a bounded timestamp
window. A receiver should persist the event ID with its effects before returning
a 2xx response and return 2xx on an already recorded ID. It should scope the
key, event type, and campaign subscription to the intended automation. It
should never treat receipt of an event as authority to operate a feeder or
trigger another physical action.

Retries retain the same ID and body. Each attempt has a fresh signing timestamp.
During key rotation, provision the new public key alongside the old one before
restarting only the sender. A retry may carry the new key ID. Remove the old
verification key after the overlap and timestamp windows required by the
receivers. Transport acknowledgments alone do not prove receiver side effects.

## Native staging

Apply migration 0014 and the runtime grants. Keep the webhook worker and
subscription management disabled until their separate flags, scoped credentials
and egress rules have been reviewed. Use the dedicated cas_webhook identity
and cas-webhook.service unit. Only this service receives the signing
credential. Provision an Ed25519 PKCS#8 DER file through the established
credential workflow. For the receiver handoff, run webhook-public-key using the
same credential directory. It prints the key ID and base64url public key.

Configure the same exact destination hostnames in the management and worker
environments. Validate the worker's effective host egress policy on IPv4 and
IPv6, including the configured resolver. The worker resolves the hostname for
each attempt, rejects mixed or nonpublic answers, pins the validated addresses,
verifies TLS against the original hostname, and uses a single request with no
redirect following. The lg1 firewall should allow only approved DNS and public
HTTPS egress for the worker and deny tunnel and privileged endpoints. The
application fixtures verify address and destination checks without transmitting
outside the disposable setup.

The pending limit is 1,000 events per subscription with up to eight attempts
per event. Delays grow to a bounded maximum with jitter. At the pending limit,
the settlement commits and the subscription records a skipped event in its
overflow counter. Owners can inspect pending, delivered, exhausted and
overflow counts on the signed settings page. Revoke to cancel queued events
while retaining delivery records. Include the subscription IDs and webhook
delivery ledger in protected backups to retain deduplication after recovery.
