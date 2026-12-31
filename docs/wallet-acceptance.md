# Integrated wallet acceptance · version 1

Wallet release requires a versioned NIP-47 conformance matrix, independent client interoperability, and an operator-attended ordinary invoice payment and NIP-57 zap from the shared balance on the exact release candidate. Verify recipient credit, proof of payment, fees, activity, replay behavior and grant revocation. No particular client is required.

This checklist supersedes earlier app-specific sign-off instructions for
[#89](https://github.com/lightning-goats/cashu-address-server/issues/89)
and [#90](https://github.com/lightning-goats/cashu-address-server/issues/90).
Historical client results remain useful. Standalone Free CAS, an additional
invitation, authenticated agent access and a public launch are separate
decisions. This matrix describes targets. It does not attest a release.

## Protocol matrix

Use [NIP-47](https://github.com/nostr-protocol/nips/blob/8b67ed190132be48668d8d0e04384e25f842435c/47.md)
and [NIP-57](https://github.com/nostr-protocol/nips/blob/8b67ed190132be48668d8d0e04384e25f842435c/57.md)
at the linked revision. The optional [NWC-05 history extension](https://github.com/nostr-wallet-connect/nwc/blob/main/05.md)
was reviewed at Git blob `d1758505d8ca385d01014a338ad9d8746c5314bb`.
Review changes before updating these references.

| Area | Required evidence |
| --- | --- |
| Connection | Pair two independent clients via QR and same-device handoff. Check signed 13194 service discovery, declared methods and extensions. Never record a connection URI. |
| Requests | Verify signed 23194, grant key, recipient, time and expiration. Bind signed 23195 to the requester and request event. Check error envelopes. |
| Encryption | Require NIP-44 v2. Treat an absent encryption tag as legacy. Refuse unsupported negotiation without processing a payment or silently downgrading. |
| Capabilities | Exercise only advertised notifications. Show that each grant can invoke only its authorized methods. |
| Account | Verify `get_info` and `get_balance` against the same available balance used by Send, excluding reservations. |
| Invoices | Exercise `make_invoice`, `lookup_invoice` and `pay_invoice`. Check amount, hash, network, description, expiry, proof and change. |
| History | Require `list_transactions` for this product. Verify NWC-05 filtering, paging and ordering, including pending work. No cross-principal result disclosure. |
| Zap | Verify the signed 9734 and exact invoice description commitment. Publish one logical 9735 only after payment. Retry the same receipt without duplicate downstream credit. Ordinary payments produce no zap. |

The six methods are product requirements. NIP-47 capability discovery
does not imply that every client implements each method. Record the actual
client versions and the tested subset per client. Test the protocol directly
for every method.

## Shared wallet checks

- Use whole satoshis internally and report exact millisatoshis over NWC.
  Reject unsupported precision, expired invoices, amount mismatches, missing
  amounts on amountless invoices and insufficient funds. Never round.
- Race Send, two grants and a disposable agent on one wallet writer. Persist
  fee-inclusive limits, reservations and results across tabs and restarts.
  Recheck revocation before a fresh commitment. Exercise repeated events,
  new requests for the same invoice, lost replies and reconnects.
- Check operation while open, locked, hidden, disconnected and closed.
  Record unavailable states. Do not move signing off device to mask them.
- For a zero-fee route test 1, 21 and 100 sats both ways. Include offline
  collection, a subsequent one-sat spend, restart, stale restore and
  duplicate delivery. Verify exact debit, spendable credit, unchanged
  backing, one liability transition and no external value dispatch.
  A locked proof with a future input charge alone cannot meet this target.
- For invoice payment require SHA-256 of the preimage to equal the payment
  hash. An internal success must report zero fees, including zero
  `fees_paid`. External controls reconcile actual cost and change. Respect
  the [internal invoice hold](payment-state.md#same-mint-boundaries).

## Evidence and operator test

Use the same signed candidate on both verification hosts. Record the
revision, artifact checksum, client versions, transport, method results,
aggregate balance deltas, fees and limits. Keep private payment details,
signer material and recovery data out of public reports. Simulations
cannot establish provider guarantees or attended device behavior.

For a separately approved attended run, confirm the recipient and maximum
total debit before each payment. Stop on an uncertain result. Reconcile
the original operation before any further attempt. Confirm both recipients'
spendable credit, Activity and proof, then revoke and show that the old
pairing cannot spend again.
