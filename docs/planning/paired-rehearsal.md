# Recovering both owners after loss of the source process

**Isolated evidence for [#91](https://github.com/lightning-goats/cashu-address-server/issues/91) and [#1](https://github.com/lightning-goats/cashu-address-server/issues/1).**
This drill adds a fresh mint, journal and reserve fixture restore to the
[packaged HTTPS test](packaged-guest.md). It uses the same executable bytes.
No package is installed. It cannot authorize a second owner.

## Reproduce with disposable identities

Use the offline environment, independent signature verification and
extraction procedure from the packaged test. Verify the signed checksums
against the existing trust anchor and match both [archive and executable
pins](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290512033).
The first package is
[the #104 candidate](https://github.com/lightning-goats/cashu-address-server/commit/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a)
and the second is
[the #102 restricted web fallback](https://github.com/lightning-goats/cashu-address-server/commit/6501293ce45b1477cb5a1e5fe4780af2f2f2f0fd).
Use this test checkout, a disposable Nutshell virtual environment at
`3ab0137b0c6b214cecc2f883be606a668ae74e60`, and
[Lightning Goats #223](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c).
The driver takes mint sources from Git objects and applies the test-only
CAS quote namespace change to a temporary copy. Run unprivileged with
only loopback, a private temporary home, and no live configuration.

```sh
bash tools/protocol-harness/packaged-guest.sh --paired \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CANDIDATE/cashu-address-server" "$FALLBACK/cashu-address-server"
```

Repeat on PostgreSQL 16 and 18. Keep the original positive-rate command
in [the packaged instructions](packaged-guest.md) as a separate control.
The paired run has an explicit zero-input-fee keyset and checks executable
digests before use. The older run uses 100 input ppk and Goats `43b57eb`.

## What the test proves

1. Start from zero fixture backing. Issue one incumbent payment and two
   guest payments, including a zap, each for 15 sats. Keep two physical
   PostgreSQL backups with streamed WAL, one before binding and one after.
   Rotate the guest route. Preserve signed encrypted history independently
   of both checkpoints. Retain only a digest of each exported receipt.
2. Stop the writers. Snapshot the Nutshell SQLite database, independent
   journal, fixture funding records, private quote mapping, and synthetic
   recovery material. Reconcile every quote with its reserve operation,
   invoice, payment hash and original amount. Compare signed promises,
   spent and pending inputs, keysets, fees, liabilities and backing.
   Refuse an older intact issuer backup, a one-sat shortfall and crossed
   funding identities even when amounts and totals agree.
3. Destroy the source temporary directory. Terminate the capture process.
   Check the separate inventory digest. Start the replay process in a new
   directory with new transport credentials, an independently opened
   issuer, journal and reserve fixture. Use the original synthetic owner and
   historical lock keys. Replay both database histories against one issuer,
   keeping signup and automatic guest deliveries closed.
4. Recover the original unspent receipts through authenticated HTTPS.
   Verify the original commitments, denial of wrong owners and uncertain
   proofs, exact retry behavior, inactive routes, the restricted fallback
   and no reissue. Spend each guest receipt once after testing both
   checkpoints. Confirm spent exports are refused. Check that an older
   database with the same financial totals fails the later spent-input
   requirement. Restart the advanced issuer and recheck the new outputs.
5. Require 15 incumbent sats, 30 spendable guest sats, 45 sats of simulated
   backing, 45 issuer liability, zero fees, no open proof reservations,
   no outgoing payments and no changes to the original recovery set.

The synthetic reserve and private quote adapter run in memory and use
fixture snapshots. The issuer ledger, signed history, native CAS services,
journal and PostgreSQL copies are real test processes and files. The
temporary private directory contains only generated test material and is
deleted on exit. This fixture co-locates disposable data for the test.
Never use it to store real keys, wallet contents or backups. It exercises
manual receipt export with generated owners. Encrypted user-vault recovery
and the two-leg wallet test have separate evidence.

## Freshness and rollback before any live decision

Use the [disaster recovery procedure](../disaster-recovery.md) and the
[guest admission contract](guest-recovery.md) for authorized host drills.
Do not run this test against a real database or connect a restored issuer
to live clients. Report only aggregate results and source versions.

| Private evidence held by the responsible operator | Required comparison |
| --- | --- |
| Cluster identity, timeline, verified base and WAL target, schema and all writer roles | Confirm replay reached the fenced target, prove writer exclusion, preserve both bindings, every suspension and pending delivery. |
| Signed admission history, key generations, journal checkpoint and independent recovery custody | Verify continuity through the last admitted operation, including rotation, eligibility and later suspensions. Hold any missing history. |
| Issuer checkpoint, keysets, fees, spent and pending records, original promises and quote registry | Compare each operation, check later swaps and spends against an independent current record. A matching total cannot rule out resurrected inputs. |
| Reserve and settlement history, backing, outgoing attempts, principal and fee liabilities | Reconcile the same cutoff, including in-flight operations, mixed-keyset fees and all later activity. Hold unexplained differences and pending attempts. |
| Independent wallet backups and histories | On fenced copies prove control of historical locks, original outputs and reservations, exact receipt history, disabled stale grants and no automatic resend. |

Record UTC capture and verification times, source high-water marks, measured
lag and recovery duration privately. Failing any comparison leaves the
affected operation on hold. Retain the existing pilot, both owners, queued
work, encrypted history and original financial state. The restricted web
fallback retains schema 31 and the compatible inbox. Never replace a
newer issuer with a stale copy or roll back to a single owner. A current
protected multi-store restore and an independent LG1 result are still
required before asking for a live decision.
