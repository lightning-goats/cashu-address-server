# Proposed CAS mint interface

Owner review is pending. This proposal is independent of the existing project
quote and fee conversion endpoints. The fixture uses the pinned project endpoint
as evidence that the patched mint accepts direct issuance into locked outputs.

## Read-only staging check

Once the HOME owner provisions the private adapter, run the keyset probe
from an approved operator session on the intended source host. The session
needs access to the provisioned claimant bearer and both client PEM files.
Run it from that session so the claimant and ordinary edge identity use the
same source host. Keep the bearer outside the edge service's credential
directory.

```sh
python3 tools/private-tls/probe-mint.py \
  --origin https://PRIVATE_MINT_ORIGIN \
  --ca /path/to/mint-ca \
  --claimant /path/to/mint-client \
  --edge /path/to/ordinary-edge-client.pem \
  --token-file /path/to/mint-token
```

The probe sends only `GET /private/cas/v1/keysets/active`. It first checks
that the claimant receives a sat keyset. The edge identity and the
connection without a client certificate each present the same claimant
bearer and must be explicitly refused. The claimant with a generated
wrong bearer must receive HTTP 401 or 403. Redirects, timeouts, an
unavailable endpoint and server certificate failures fail the probe. The
JSON output contains outcome labels and HTTP statuses only. Record the
reviewed result in the deployment issue. Proof issuance, recovery scope
and the deployed ingress routes have separate acceptance procedures.

## Quote creation and lookup

- The claimant authenticates over encrypted private transport using mTLS and a
  dedicated, revocable CAS credential. HOME routes the verified CAS client
  identity to a dedicated endpoint. The ordinary edge identity must fail even
  when it originates from the same tunnel address.
- Use an opaque unique operation UUID in a CAS-specific namespace. Bind it to
  amount in sats, unit, expected description digest, expected keyset, NUT-20
  public claim key and ordered blinded outputs. Exact retries recover the
  original verified BOLT11. Conflicting terms fail. Mint identity, payment hash,
  expiry and BOLT11 signature are checked before the invoice is returned.
- Require a durable off-host acknowledgment for the operation's frozen routing,
  amount, claim secret and blinded output material before creating an invoice.
  Resume the same quote and outputs after timeouts. Do lookup by operation
  identity and reconcile late settlement.
- Retain the original BOLT11, its output commitment, stable settlement
  timestamp and issuance state for the lifetime of recoverable payments.
  A separate recovery identity needs read-only lookup by operation after
  expiry. Refuse this identity on creation and issuance routes. Use the
  same settlement timestamp for live polling and recovery so recreated zap
  receipts retain the original event ID.
- The adapter must enforce exact outputs on all claim paths, including the
  existing public issuance endpoint, or prevent those paths from claiming CAS
  quotes. Test an authenticated claim to altered outputs before the first
  successful issuance. Authorizing CAS on a private route while leaving the
  normal mint claim unrestricted would leave a bypass.
- Restrict authorization to CAS quote creation, status and issuance. Restore
  original outputs through NUT-09. Continue verifying NUT-07 and NUT-12 on the
  chosen keyset. Existing mint and project clients must continue working.

## Keyset changes

Pinned Nutshell's standard issuance path rejects outputs for inactive
keysets. Rotating a mnemonic keyset deactivates the previous keysets of the
same unit. CAS has frozen the keyset and blinded outputs by invoice
admission, so a change requires coordination before deactivation.

Pause new admissions and let requests that were already admitted finish.
Use the [operator report](native-staging.md#read-only-operator-report) to
inspect `pending_issuance_by_keyset` for the affected keyset. It includes
operations without a locally recorded invoice, unpaid invoices including
expired invoices, and paid payments without durable issuance. Reconcile
ambiguous and late settlements with the mint and independent journal. An
operation stays in the report until its issuance is durable. A keyset
absent from the report has no tracked CAS issuance backlog at that
snapshot. The HOME owner still checks other mint clients and recovery
obligations before any keyset change.

If HOME needs to deactivate a keyset with unresolved invoices, the
adapter needs an approved and tested way to complete the exact frozen
outputs under that original keyset. Verify original key lookup, issuance
and restore with an outstanding invoice during staging. The operator
report is local CAS evidence for the handoff.

## Trust

The CAS claimant prepares the recipient's NUT-11 secret and output blinding
factors. The recipient controls the spending key. The per-quote NUT-20 claim
credential belongs to CAS. Before the commitment is recorded, compromise of
the party preparing or approving outputs can substitute a different lock. The
mint sees blinded points and cannot inspect the hidden lock. The mint-side
commitment limits changes after registration and does not settle that earlier
trust window. Once the locked proofs exist, CAS can retain, deliver and reveal
them while redemption requires the recipient key. Mint availability and
solvency remain dependencies.
