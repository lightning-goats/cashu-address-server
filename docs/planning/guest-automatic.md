# Optional automatic inbox for an invited guest

**Experimental schema 32. Invitation on hold.** This branch is separate
from the signed schema 31 [manual recovery pair](packaged-guest.md).
No new artifact, role, grant, account, migration or pilot change is approved
for deployment. A Direct Cashu payment to an opted-in address remains
independent of this inbox for Lightning receipts.

## Contract

The prior build allows signed manual collection by the guest. That leaves
the first row of the [invitation matrix](../inbox.md#guest-recovery-gate-for-an-invitation-build)
unmet. This change keeps that default. In an isolated copy only, after
checking the existing migration inventory and the [guest binding](guest-recovery.md),
apply 0032 and the matching native role file. Preserve the fixed owner's
settings. Use the same `CAS_GUEST_AUTOMATIC_SINCE_UNIX` cutoff on the
claimant and inbox for the test, at or after `CAS_GUEST_SINCE_UNIX`.
The automatic inbox must also be enabled on the web edge and inbox.
Omission leaves guest automatic access off. Choose a fresh cutoff for
a new activation. Never reuse a previous activation as a recovery step.

* At original admission the claimant freezes policy under the route lock.
  Only an ordinary guest payment admitted at or after both cutoffs can
  receive the extra permission. In the payment transaction the claimant
  records the original cutoff and seals the permission with the existing
  delivery handoff key and a distinct purpose. This binds the operation,
  domain, both owners and aliases, both cutoffs, admission time, route
  version and amount. No backfill, journal replay or retry issues a seal.
* A fresh signature for the existing challenge binds the session to the
  signer. The session carries one principal in server memory. The caller
  cannot select an owner. Idle and absolute limits stay at ten minutes and
  eight hours. Exports recheck expiry without extending it.
* Only the claimant can insert permissions among runtime roles. The inbox
  reads a filtered view, never the base payment table. Polling, pagination
  and export require a valid seal, recorded invoice, payment, issuance,
  active matching guest and current original route. Neither suspended nor
  rotated bindings qualify. Export repeats the eligibility check after
  obtaining fresh proof status. Only a complete unspent set may leave.
  Spent operation IDs can be listed again. A spent export returns 409.
  No new relay job, zap, public enrollment or spending right is enabled.

## Recovery and rollback

The original permission prototype kept the seal in the payment row. A
verified physical backup taken after issuance but before rotation restored
one eligible guest ID even without replay. The revised design keeps only
the **unattended permission** in an unlogged table. All payment records,
original policy, encrypted proof sets and manual recovery evidence remain
durable. After a database crash or failover historical receipts can require
a signed manual claim. Keep the guest cutoff unset during recovery. Follow
the [restore checks](../disaster-recovery.md) including exclusion of the
permission table's data from logical dumps. A filesystem copy of a running
database or an unfiltered logical dump is unsupported. Verify zero recovered
permissions before enabling any listener.

For a restricted rollback, freeze new work, retain both owners, schema 32,
the current role grants, issuer, journal, wallet data and all pending work.
Disable guest automatic access and revoke agent permissions. Only use a
compatible reviewed manual reader. Keep CAS Direct disabled for new work.
Reopen locked vaults under matching restricted assets and settings.
An interrupted automatic wallet claim may recover its existing signed
outputs on unlock even after CAS guest sync has been disabled. A pending
manual claim uses the Recover control. Hold unclear outcomes for
reconciliation. Never reissue or trigger a new swap for a lost reply.

## Reproduction

Use [the isolated toolchain and native package checks](packaged-guest.md).
Build this revision twice from clean Git objects in private disposable
directories. Verify both complete package inventories, source revision,
deployment class and identical checksums before testing. Only use a locally
built copy for development, or a separately trusted artifact received under
an approved transfer. An expected executable digest by itself is insufficient
provenance. Set `CAS_TEST_GUEST_SHA256` to the independently compared
schema 32 executable digest. Do not substitute these bytes for the signed
native pair. Use the pinned #104 and #102 archives as indicated below.

Run as an unprivileged user with only loopback on PostgreSQL 16 and 18,
with a fresh test home, generated identities and no live credentials.

```sh
bash tools/postgres/test.sh "$PG_BIN"
bash tools/postgres/test-admission-boundary.sh "$PG_BIN"
bash tools/postgres/pitr-test.sh "$PG_BIN" --journal

export CAS_TEST_GUEST_SHA256
bash tools/protocol-harness/packaged-guest.sh --guest-automatic \
  "$GOATS_43B57EB" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" "$GUEST_32_BIN" "$CAS_102_BIN"
bash tools/protocol-harness/packaged-guest.sh --guest-transition \
  "$GOATS_43B57EB" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" "$GUEST_32_BIN" "$CAS_104_BIN"

# Supply the offline #109 wallet, SDK, browser and listener settings below.
bash tools/protocol-harness/packaged-guest.sh --inbox-both \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" "$GUEST_32_BIN" "$CAS_104_BIN"
```

* `--guest-automatic` covers the two original signed sessions, cross-owner
  and zap denials, pending and incomplete proofs, suspension while awaiting
  mint status, rotation and logical restore. Restore physical backups from
  before guest binding, before payment and after issuance with streamed WAL.
  Keep zero restored automatic IDs, authenticated original manual access
  and one spend per proof set. At 100 input ppk, 15 gross credits 14.
* `--guest-transition` starts on #104. Three older receipts from schema 31,
  disabled mode and before the cutoff stay manual-only. Fetch 51 subsequent
  IDs in two pages. Compare exact originals, deny an already spent set,
  import a journal row twice, change policy, then confirm manual recovery
  with #104 on the additive schema. Keep all 54 financial obligations.
* `--inbox-both` uses [the #109 browser setup and inventories](inbox-continuity.md#reproduce).
  The fixed owner collects 15 automatically. A separate 15-sat zap remains
  unspent. Start the guest at zero with no guest invoice. Ordinary Send
  and private MCP must take spendable balances 15/0 → 14/1 → 15/0 on
  30 sats of unchanged backing. Only after revocation admit a separate
  ordinary 15-sat guest payment. Interrupt its automatic swap after
  commitment. Switch to #104 and the restricted wallet. Require the same
  four signed outputs, one credit, the original histories, 15/15 spendable
  and 15 unspent in the zap. Reconcile 45 backed against 45 outstanding,
  zero fees and no outbound payment. This uses the zero-rate fixture.
  The first harness tried to click Recover after automatic recovery had
  already finished. The two modes now assert their own unlock behavior.

The two SDKs, native services, local TLS, browser vaults and issuer are
exercised in isolation. Signer, relay, authorization server, settlement
and reserve are disposable fixtures. The browser rollback reopens the
same profiles. Use the separate [historical wallet rehearsal](historical-wallets.md)
with `--binding-both` for fresh-profile recovery against the reconstructed
guest binding after the Direct return. Independent verification, protected current
recovery, funding, attended use and operator decisions remain open.
