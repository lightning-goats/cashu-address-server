# Free guest recovery and independent verification

**Development only.** Keep the invitation, grants, transfers and release on hold.
[Master objective](CAS-Master-Goal-Mitra.md) · [#91](https://github.com/lightning-goats/cashu-address-server/issues/91) · [#1](https://github.com/lightning-goats/cashu-address-server/issues/1)

## Starting point

HOME used CAS `08dd49d7db07b14f460620239e87e60b7da23a0a` and
[Lightning Goats `43b57eb6`](https://github.com/lightning-goats/lightning-goats/tree/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad).
The December 31 deployment handoff in [#1](https://github.com/lightning-goats/cashu-address-server/issues/1)
reports a fixed wallet, schema 28, a retained-value inbox backport, and older web
and worker builds. The first 28 migration files match that inbox source. The
reference wallet and the deployed wallet use different source trees. A live
process or complete restore cannot be attested from a commit. LG1 is the
sole financial writer. Keep HOME's journal available and earlier writers fenced.

## Contract

* The signed manual recovery pair applies `0031_guest_manual_recovery.sql`
  after the 28 public migrations. This branch also requires
  [0032 for optional guest collection](guest-automatic.md). Reapply the
  matching `deploy/native/roles.sql` on a disposable copy. Compare all applied
  checksums first. Some rehearsal trees used 29 and 30 for different changes.
  Stop on unknown or divergent history. Never renumber it or backfill admission.
* A fixed incumbent must already be provisioned. The paired configuration adds
  `CAS_GUEST_FREE_OWNER`, `CAS_GUEST_FREE_ALIAS` and `CAS_GUEST_SINCE_UNIX`
  together with `CAS_FIXED_FREE_OWNER` and `CAS_FIXED_FREE_ALIAS` to web,
  claimant, recovery and inbox. The UTC cutoff is an immutable operator policy.
  Absent guest settings leave the feature off. No live defaults change.
  Preserve the incumbent automatic inbox, retained-mode flag and delivery fences.
  Keep organization, public enrollment, retarget and unrelated routes closed.
* The guest signs an exact address and route with a separate owner, transport and
  spending key. Verify possession, backup and independence first. No public
  profile or request disclosure is needed. Direct consent is per current route.
  Guest resolution requires both current consents and independent keys. Recheck
  both before sending. The incumbent remains individually accessible.
* The claimant records database time under the route lock, before journal upload
  and before returning any invoice. The authenticated capsule binds operation,
  owner, domain, name, historical route and request, admission time, cutoff,
  amount, invoice terms and original outputs. Database checks reject a missing
  cutoff on a newly bound address, including from a stale writer.
* Import requires matching policy and an authenticated historical route. It
  checks the mint's original quote and claim commitment. Guest replay is
  restore-only. Missing or partial promises, an unresolved lease, conflicting
  terms or missing issuance require reconciliation. Never issue replacement
  proofs. Replaying a record may not reactivate a relay job or a zap receipt.
* The manual proof envelope authenticates the stored guest binding, route,
  admission and amount in a separate encryption context. Signed list and
  export accept the guest only for this evidence. Fresh NUT-07 must confirm
  the entire original proof set unspent. A new signed request may retrieve
  the same proofs following a lost reply. Redemption can succeed only once.
  Unknown, mixed, pending or spent status cannot unlock a partial guest credit.
  Historical records without a witness remain blocked for operator review.

## Restore while isolated

Retain a complete base backup, WAL, journal, key history, issuer and reserve
state and both encrypted wallet backups with separately protected credentials.
An enrollment export supplements that recovery set. Capture after first binding
and every rotation or suspension, while admissions are paused. Preserve every
generation. Do not resume before independent custody acknowledges the newest
generation. This procedure is a manual gate. The service cannot certify custody.

Use `python3 tools/postgres/guest-history.py --help`. The tool accepts an absolute
`--psql` path, local Unix `--socket`, `--database`, `--user`, `--domain` and a
private `--archive` path. Use `capture --recipient FILE` with an age recipient
file. Store the printed ciphertext digest independently. Have the designated
operator sign the ciphertext with `ssh-keygen -Y sign` in namespace
`cas-guest-history-v1`. Pin the authorized public signer as `cas-recovery`
independently of the archive. Never trust a key or digest supplied by the archive.

1. Stop writers and publishers on the recovery network. Restore the earlier
   database into an isolated copy. Verify no unexpected receiver or sender can
   contact it. Keep the prior system intact and paused for comparison.
2. If the guest is absent, use `restore --fenced-copy` with `--identity`,
   `--signature`, `--allowed-signers` and the separately inventoried latest
   `--expected-sha256`. The restore inserts one account, its **inactive** address
   and all encrypted route versions in one transaction. It refuses conflicts.
   No direct consent is restored. If binding already exists, use authenticated
   WAL and compare complete history. If the existing binding has a verified
   shorter route sequence and WAL cannot supply the missing tail, add
   `--complete-bound-routes` on the fenced copy only. It requires the same
   account including suspension, same immutable address and cutoff, and
   row-for-row equality of the entire existing prefix. It rejects a newer
   or equal-length sequence. The single transaction deactivates the address
   and appends only the missing encrypted versions. It never grants consent
   or updates a historical key. Preserve older consent as evidence and
   require a new owner review before reactivating any recovered binding.
   Do not replace newer rows with an archive.
3. Use the existing offline [recovery workflow](../disaster-recovery.md) for every
   journal obligation with the recovery lookup role. Reconcile mint state,
   restored proofs, settlement time, original zap identity, locks, outstanding
   liabilities and both owner histories. Rehearse missing inputs, wrong keys
   and duplicate import. Keep unexplained outcomes fenced.
4. Before binding, a verified prior fixed build is a possible binary fallback.
   After binding, freeze new work and retain schema, both accounts, history,
   keys, pending jobs, replay guards and manual collection. Use only a separately
   qualified two-owner binary or a forward repair. Keep a complete encrypted
   copy and never rewind the financial database to one owner. No two-owner
   fallback has been approved.

## Reproduction and handoff

For both physical backups, streamed WAL verification, real service processes,
a lost route rotation and a restricted two-owner rollback, use
[the packaged exercise](packaged-guest.md). The source-level test below
provides additional malformed-history coverage.

Use the [pinned disposable harness](../protocol-tests.md#reproduce), PostgreSQL
16 or 18, nginx, OpenSSL, age and OpenSSH. Run without production credentials,
inside an isolated network with only loopback. Use the same source commit throughout.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
bash tools/postgres/test-admission-boundary.sh "$PG_BIN"
bash tools/postgres/test.sh "$PG_BIN"
bash tools/protocol-harness/run.sh --guest-recovery "$GOATS_FIXTURE" "$NUTSHELL_FIXTURE" "$PG_BIN"
bash tools/postgres/pitr-test.sh "$PG_BIN" --journal
```

HOME on January 1 reproduced two unstamped legacy projections. The new native
HTTPS test passed on both PostgreSQL versions with scoped logins. Separate
logical checkpoints precede guest binding and payment admission. Two guest
payments (ordinary and signed zap) survived rotation, missing replies and
repeated recovery. The same proofs redeemed once each for 14 of 15 sats at
the fixture's positive rate. One incumbent control remained automatic. Three
issuer operations, zero replacement issuances, zero reserve payments. Failure
injection covers an incomplete NUT-07 result, partial spend and pending state.
The separate physical PITR test covers a single prior obligation. The reference
issuer pin for this test is `31fc04ef`. Test the fee change separately with
[the issuer suite](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests/zero-fee.md).

LG1 should repeat on the identical packaged revision, verify ingress, private
mint boundaries and positive inbox load, and return only aggregate results.
A current paired physical restore, signed package verification and proven
two-owner fallback remain invitation gates. Do not attach configuration,
backups, user data, route material or payment identifiers to the issues.
