# Public invoice settlement decision · 1 January 2027

**Keep project BOLT11 and zap melts through this mint disabled.** An
address payment can use opted-in, recipient-locked Direct Cashu. That
path issues no invoice, preimage or zap receipt. Neither the wallet nor
an NWC or MCP caller may reinterpret an invoice as an address payment.

## Evidence and question to retain

HOME ran `python3 -ISB provider_surface.py "$PINNED_SDK"` from
[the issuer tests](https://github.com/lightning-goats/lightning-goats/tree/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests).
All nine SDK blobs and six local bridge inputs matched. The guard is still
required. The [reviewed source map](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests/zero-fee.md#can-an-ordinary-public-invoice-have-one-winner)
covers receive modes, polling, provider-side cancellation and the
wallet-facing API. The [Breez receive guide](https://sdk-doc-spark.breez.technology/guide/receive_payment.html)
documents caller preimages. Knowing one does not establish who won.
The provider's own node operations do not give a wallet caller the same
authority. Polling may itself process a receive. Ordinary invoice expiry
does not settle the question of in-flight parts.

**Prepared question, unsent.** For a specifically identified receive
with a bound amount, network, description hash and payment hash, what
supported wallet operation and durable status query establish exactly one
outcome between external settlement and permanent exclusion of every
external settlement path? Please identify the version and documented
guarantees for a partial multi-part payment, an accepted or settling HTLC,
Spark alternatives and replacements, late transfers, lost responses,
process restarts, delayed retries and retention beyond invoice expiry.
How can the wallet authenticate the decision after a restart, distinguish
unknown from excluded and recover the same payment proof for the winning
claim without disclosing it early? Which component is authoritative when
a timeout and a late external receive disagree?

## Two options for future invoices

| Concern | Supported Spark extension | Separately controlled hold-invoice backend |
| --- | --- | --- |
| Decision surface | Require an explicit supported exclusion operation covering the Lightning and Spark paths. A wallet-local flag is insufficient. | [AddHoldInvoice](https://lightning.engineering/api-docs/api/lnd/invoices/add-hold-invoice/) binds a supplied hash. [CancelInvoice](https://lightning.engineering/api-docs/api/lnd/invoices/cancel-invoice/) and [SettleInvoice](https://lightning.engineering/api-docs/api/lnd/invoices/settle-invoice/) have different state preconditions. [LookupInvoiceV2](https://lightning.engineering/api-docs/api/lnd/invoices/lookup-invoice-v2/) exposes an invoice and its HTLCs. These interfaces alone give no atomic commitment with CAS or the issuer. |
| Liquidity and availability | Retain the existing reserve route, pricing and service dependencies. Measure timeouts and availability for withheld or delayed decisions. | Maintain inbound capacity, online node, channels, fee buffers, HTLC deadlines and operational coverage. Partial parts may tie up capacity. Prove safe resolution within those deadlines and under outage. |
| Custody and recovery | Review any new caller preimage store, identity scope and proof recovery. Preserve the original provider reference and signer custody. | Isolate invoice-only permissions and preimage custody from the application. Require tested node and channel recovery, state continuity and safeguards against replay of an older database. |
| Accounting and migration | Distinguish an external inflow from an internal liability transfer. Check provider fees and duplicates independently of invoice status. | Reconcile a second balance, settlement journal, liquidity costs and adjustments to the reserve. Define a new issuance boundary. Retain the existing issuer for every invoice already issued. |

**Disposition.** Preserve the deployed backend and guard. First evaluate
a documented, supported extension if evidence becomes available. A new
backend would need its own design review, custody, liquidity plan and
separately approved staging. No provider contact, new service or issuer
switch is authorized by this analysis.

## Proof required before reconsideration

- Persist one origin and decision record before exposing the invoice. Bind
  network, hash, amount, description or signed zap request, payer operation,
  authenticated beneficiary, mint and original provider reference. Block
  duplicate winners across ordinary claimant, internal melt and retry paths.
- Reserve the actual inputs at the issuer before exclusion. Test other
  writers and alternate clients. A local browser reservation cannot prevent
  another holder from using the same proofs.
- Exercise a definitive external winner, exclusion, partial and in-flight
  parts, concurrent claim, late replacement, stale reply, lost response,
  each process restart and backup restore. Re-query the original operation.
  Missing, ambiguous, contradictory, canceled without attribution or expired
  results stay on hold. Never both release inputs and issue value.
- For an external winner, settle only through the original claimant and
  reconcile reserved inputs before release. For a definitive internal
  decision, durably consume the reservation once and create one recoverable
  entitlement before releasing proof. Require a matching payment hash,
  zero fees including `fees_paid`, exact change and one spendable credit.
  A second, unexpected inflow stays in suspense for independent review.
- Verify ordinary invoice and zap intent, one signed receipt where required,
  no receipt on ordinary payments, no duplicated downstream credit, issuer
  liabilities and reserve reconciliation. Demand evidence from the actual
  backend and an independent verifier. A simulated control is insufficient.
