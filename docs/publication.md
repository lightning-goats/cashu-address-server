# Private delivery and zap publication

The claimant writes encrypted, role-specific handoffs after settlement or
issuance. The delivery handoff holds the original mint, locked request and
verified proofs. The receipt handoff holds the exact signed zap, verified
invoice, paid timestamp and expected receipt public key. The workers do not
need the claim material or route decryption key.

`cashu-address-server deliver` builds a kind 14 NUT-18 payment rumor, seals
it and gift-wraps it with the pinned Rust Nostr library. The payload includes
the original request ID, mint, unit and proofs. The receiving key comes from the
original payment route. Ordinary retries always send the stored signed gift.
Only encrypted Nostr gift wraps go to relays. [NIP-17](https://github.com/nostr-protocol/nips/blob/master/17.md)

`cashu-address-server sign-receipts` signs kind 9735 only from a paid handoff.
The signer must match the key advertised by LNURL. The worker rechecks the
zap's signature and exact BOLT11 description hash and uses the paid timestamp.
The receipt preserves the original zap and relevant target tags. Preimage
publication is excluded because the current private mint API does not provide
one. [NIP-57](https://github.com/nostr-protocol/nips/blob/master/57.md)

Each publication and its initial relay rows are persisted in one transaction.
Per-relay acknowledgments and retry state are separate. Retries use a bounded
delay and send the exact stored event. Acknowledgment means the relay accepted
that event. The WebSocket client matches the ACK to the event ID, establishes TCP
only to a vetted public DNS result, and verifies TLS for the original hostname.
Restrict outbound traffic independently at deployment.

The claimant and delivery worker share only the `delivery-handoff-key` for
that lane. The receipt handoff uses a different `receipt-handoff-key`. Provision
`delivery-signing-key` only to the delivery process and `receipt-signing-key`
only to the signer. Set `CAS_RECEIPT_PUBLIC_KEY` and `CAS_RECEIPT_RELAYS` on
the claimant only after staging the signer. The receipt worker uses
`CAS_RECEIPT_RELAYS` and the delivery worker uses `CAS_APPROVED_RELAYS`.
Use independent scoped PostgreSQL users and service units.

The disposable end-to-end fixture exercises same-envelope relay retries,
wallet recipient decryption, rejection by an unrelated wallet, and verified
receipt tags after settlement. It uses a relay fixture rather than public relay
delivery. Stock-device delivery, aged-envelope refresh, NUT-07 state checks,
private inbox and restore drill are separate acceptance gates.
