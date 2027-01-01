# Personal payment state

Admission resolves an active address and freezes its wallet route version,
exact description, mint, payment amount, fee estimate and denomination keys.
The PostgreSQL write checks that the selected address and account are still
active and that enrollment has committed no more recent version. Stable
operation IDs allow exact retries. Validated zap event IDs provide a second
deduplication key scoped to the domain. Distinct ordinary operations at the
same price remain independent.

The encrypted journal capsule holds the original request, owner and route,
payment terms, exact description, NUT-20 key, and NUT-11 output material.
A separate recovery service must write the complete capsule durably and
authenticate its acknowledgment before invoice creation. The store accepts
the matching digest at this internal trust boundary and requires that
confirmation before returning a usable claim plan or persisting an invoice.
The recovery receiver uses durable writes and scoped authentication. Verify
independent recovery storage and the transport boundary for the target
installation.

Invoice insertion verifies signed BOLT11 terms using a configured signer.
The private mint adapter must verify its quote response and authenticate
settlement before marking the operation paid. Late payment is accepted for
the original quote and hash. The settlement update queues issuance and, for
a validated zap, receipt construction in the same transaction.

Workers lease a due job with a random fencing token. Expired or replaced
tokens cannot reschedule or complete issuance. A recovered response must
match the original output order, denominations, denomination keys, and
NUT-12 evidence. Successful completion atomically stores one encrypted proof
set and queues private delivery. See the [protocol tests](protocol-tests.md)
for the end-to-end fixture and its limits.

## Same-mint boundaries

An address identifies a recipient. Only the wallet owner or a scoped grant
can authorize a debit. An address-only request may use a compatible Direct
Cashu request with recipient consent before creating an invoice. Recheck
the mint, lock, request and recipient's usable relay hints before committing.
If delivery is uncertain, retry the saved transfer. An external fallback
requires a definite ineligibility decision before submission and explicit
approval of the price.

An existing BOLT11, a request for an invoice and a zap all retain their
invoice semantics. Never report a gift as payment of an invoice.

Internal settlement of public invoices remains blocked. The backend would
need to exclude **every** external payment, including in-flight parts, and
recover that decision after a lost reply. Knowing a preimage, observing
expiry, cancelling an outgoing payment or seeing no transfer is insufficient.

| Authoritative outcome | Required behavior before enabling this route |
| --- | --- |
| Unknown | Keep the original reservation. Query by the same operation ID. No second dispatch. |
| External winner | Reconcile the inflow and issue once through the original claimant. Release unused reserved proofs only when confirmed. Never reveal the winner's proof to the losing caller. |
| External payment irrevocably excluded | Consume the reserved proofs and create exactly one recoverable obligation. Fence competing claims and return a matching preimage to the winning principal only after finality. |
| Contradictory evidence or late extra inflow | Account for each distinct inflow separately and hold for reconciliation. Do not issue twice. |

The mint, journal and wallet have separate durability boundaries. Prove
recovery after interruption between each pair of writes. Payment, delivery,
redemption and available balance are separate observations. Never infer
delivery eligibility from journal presence or restoration time.
