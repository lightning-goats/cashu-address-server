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
The separate recovery receiver implements durable writes and scoped bearer authentication. Its TLS ingress and independent recovery storage still need to be staged.

Invoice insertion verifies signed BOLT11 terms using a configured signer.
The private mint adapter must verify its quote response and authenticate
settlement before marking the operation paid. Late payment is accepted for
the original quote and hash. The settlement update queues issuance and, for
a validated zap, receipt construction in the same transaction.

Workers lease a due job with a random fencing token. Expired or replaced
tokens cannot reschedule or complete issuance. A recovered response must
match the original output order, denominations, denomination keys, and
NUT-12 evidence. Successful completion atomically stores one encrypted proof
set and queues private delivery. Envelopes, relay retry, receipts, the
authenticated mint client, off-host replay, and the HTTP callback are next
integration work. No payment feature is exposed by the HTTP binary yet.
