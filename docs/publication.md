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
It tries up to three vetted addresses within the existing five-second deadline,
with a 1.5-second TCP, TLS and WebSocket handshake budget per address. A failed
handshake moves to the next address before the client sends an event.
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
receipt tags after settlement. Its relay refuses the first attempt, accepts the
same signed event on retry, and then evicts the acknowledged gift. The inbox
stays empty during a failed proof observation. After a fresh partial-spend
observation, the CAS delivery worker stores and delivers a fresh wrap containing
only the original unspent proofs. Stock-device delivery, public relay behavior,
and the off-host restore drill remain acceptance gates.
The separate `tools/relay-tls/test.sh` fixture verifies WebSocket framing over
TLS. Its first destination presents a valid certificate for the wrong name.
CAS rejects that certificate and publishes the signed gift to the next
destination. A separate subscription retrieves the stored gift and the
recipient decrypts it. The fixture uses disposable certificates and the
production handshake after public address selection.
Owners can use the [private inbox API](inbox.md) for status and recovery.

The delivery process checks the original proof set at the configured public
mint's NUT-07 endpoint on a bounded schedule. It records the last observation
and counts of unspent, pending and spent proofs. A failure records an unknown
state. A complete spent result stops new delivery attempts.

The refresh window is four days from creation. This leaves room for the
encrypted envelope's randomized timestamp within the pinned Android listener's
seven-day lookback. An aged envelope is held while proof status is unavailable.
After a fresh mint observation the worker encrypts only the original unspent
proofs to the original wallet transport, preserving the request ID. It archives
the older encrypted event and relay history before scheduling the new event.
A disposable scenario advances the deadline past the wallet's lookback,
simulates an outage, then observes a partial spend with a pending proof and
confirms only the remaining unspent proofs are sent.

The separate disposable mint test exercises the pinned Goats NIP-17 transport
with valid signed wraps and the Android listener's seven-day subscription rule.
After eight simulated offline days, the aged gift falls outside the window even
before the fixture relay evicts it. The recovering wallet sees a fresh gift and
a separately signed duplicate with the same proof set. Nutshell accepts a single
14-sat redemption and rejects the duplicate. This test models relay retention and
the wallet's subscription locally. [Protocol test evidence](protocol-tests.md)
