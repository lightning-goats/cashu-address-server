# Recover a lost CAS host

Recover first in an isolated PostgreSQL instance from the last verified database
backup or point-in-time restore. Preserve the old volume and the independent
encrypted journal. A database backup must include account, address, wallet route,
payment, publication and deduplication records. The independent journal covers
original financial inputs that may be newer than the recovered database.

## Journal storage errors

If the recovery receiver cannot sync a record or its containing directory,
it returns HTTP 503 without acknowledging the append. A new invoice
requires a durable acknowledgment. After storage recovers, retry the
original operation. If a matching record remains from an interrupted
directory sync, the receiver durably syncs the directory before returning
the acknowledgment.

Run `tools/recovery/test-sync-failure.sh target/debug/cashu-address-server`
after a development build. It uses `strace` to return `ENOSPC` at the file
and directory sync calls of a disposable receiver. It verifies both refusals
and compares the retained record before and after an exact retry. Device
capacity and exhaustion on the deployed storage require a host rehearsal.

## PostgreSQL base backups and WAL

`tools/postgres/pitr.py` provides native PostgreSQL base backups, WAL archiving, and a read-only point-in-time recovery setup. Use the same PostgreSQL major version as the source and a Python 3.11 release with `tarfile` extraction filters. The dedicated CAS cluster must use its default tablespaces. Keep the base and WAL together by cluster identity. Enroll the backup connection with its own replication identity and credential. The tool uses libpq's ordinary private credential lookup and does not take passwords on the command line.

The lg1 owner should select an encrypted backup destination on existing protected storage with a failure domain separate from lg1. Verify the mount and the identity of its destination before enabling archiving. Use separate private directories for WAL and base backups, with mode `0700`. The archive filesystem needs working hard links and directory fsync. An old mountpoint left writable underneath a missing backup mount can look like successful local archiving. Use the host's mount admission and monitor archival failures and WAL disk growth before enabling any pilot payments. Keep all WAL reachable from retained base backups and keep custody of the journal and historical keys separately.

Have the database owner configure `wal_level=replica`, `archive_mode=on`, and an `archive_command` following this template. Use the operator's approved PostgreSQL startup procedure for the required changes.

```conf
archive_command = '/opt/cashu-address/current/tools/postgres/pitr.py archive /protected/cas/wal "%p" "%f"'
```

The command accepts an identical retry and refuses to overwrite a conflicting WAL file. Base backups are verified with `pg_verifybackup` before publication into their final directory. A retained checkpoint marker gives an exact replay target. Create one only when needed for a staged drill or an approved recovery boundary, and record the database, timeline, UTC time, and restore-point name in protected operational evidence.

```sh
/opt/cashu-address/current/tools/postgres/pitr.py base \
  /usr/lib/postgresql/16/bin /protected/cas/bases cas-20261206 \
  --host /run/postgresql --user cas_backup

psql -d cashu_address -c "SELECT pg_create_restore_point('cas-reviewed-checkpoint');"
```

On the isolated recovery host, create private, owner-only directories for socket and recovery scratch. Run the following as the PostgreSQL recovery owner. The example assumes that identity is mapped to a PostgreSQL superuser by local peer authentication. Adjust the local mapping under the isolated host's policy if needed.

```sh
/opt/cashu-address/current/tools/postgres/pitr.py prepare \
  /usr/lib/postgresql/16/bin /protected/cas/bases/cas-20261206 \
  /protected/cas/wal /private/restore/db /private/restore/socket cas-reviewed-checkpoint

/usr/lib/postgresql/16/bin/pg_ctl -D /private/restore/db -l /private/restore/postgres.log -w start
psql -h /private/restore/socket -p 55432 -d cashu_address \
  -c 'SELECT pg_is_in_recovery(), pg_get_wal_replay_pause_state();'
```

Require `pg_is_in_recovery()` true and replay state `paused` before comparing the restored records. Their combination establishes that the configured recovery arrived at its target and remains read-only. The isolated configuration listens only on the provided Unix socket, uses the backup timeline, and disables archiving. If the requested target lies on a later timeline, identify the correct lineage and prepare a separately reviewed recovery. Do not connect live writers to this instance. Continue with the journal and mint checks below before any promotion or restart of production writers.

## Verify the writer fence

An admission pause lets existing obligations finish. A restore requires a
separate check that the old deployment can no longer change financial state.
Perform this check inside a disposable rehearsal or an approved recovery window.

1. Inventory every enabled unit, scheduled job and replica using the original
   database. Include the receipt signer, delivery, inbox, claimant and web
   processes, the cleanup timer and any optional billing or publication workers.
2. Stop the old writers and prevent automatic restart or failover. Check the
   service manager, running processes and database sessions independently.
   An idle worker can reconnect later. Test that the old identities cannot
   write or contact the issuer to initiate a second claim.
3. Keep the restored database isolated from public traffic and background jobs.
   If the original host cannot be reached, require independent evidence of
   isolation from the database and issuer operators. Stop on any uncertainty.
4. Record the fence checks and checkpoint boundary privately. After reconciliation
   start one compatible set of workers with new admissions still paused. Check
   both previously issued and outstanding receipts, retry deduplication and
   signer availability before deciding whether to reopen.

## Make the isolated recovery copy writable

Keep the checkpoint and WAL immutable. While replay is paused, record the
restore target, timeline, replay position and observed obligations. Verify
the original writer fence, ownership and route history and availability of
the independent journal and read-only mint comparison. Stop on a mismatch.
The read-only instance cannot run migrations or import journal rows.

For a disposable point-in-time rehearsal, use the recovery owner on the
isolated socket only. Follow the transition in
[the journal rehearsal](../tools/postgres/journal-pitr-step.sh).
At the confirmed named target, call `SELECT pg_wal_replay_resume();` on the
isolated copy. Wait for `SELECT pg_is_in_recovery();` to return false.
In a new session verify `SHOW transaction_read_only;` reports off and
recheck the target data and isolation before allowing a migration or import.
If recovery does not finish, stop and investigate the target and timeline.
A logical dump restored into a fresh writable database needs the same
isolation and data checks but has no paused WAL replay to resume.

For the [optional guest inbox](planning/guest-automatic.md) on schema 32,
leave guest automatic collection disabled during recovery. Preserve the
payment, admission, policy, encrypted proof and journal records. Exclude
the **data only** of `public.guest_automatic_permission` from logical
exports with `pg_dump --exclude-table-data=public.guest_automatic_permission`.
The permission table is unlogged. A verified physical restore should also
have zero rows in it. Check that table and `guest_automatic_inbox` on the
isolated recovery copy before opening any listener. Stop if either count
is nonzero. Never backfill permissions or reuse a writable data directory
as evidence of a clean restore. Confirm signed manual access to the original
unspent sets before considering any new admission or opt-in.

This creates a writable recovery workspace. Production failover requires
separate authorization, reconciliation and a controlled return to service.
Keep the original writers fenced and public access closed throughout.

## Prepare the isolated database

1. Use the signed application revision appropriate for the recovered schema.
   Set the admission pause and keep all production workers stopped. The
   operator must fence the original database and claimant credentials before
   allowing this copy to become a writer. PostgreSQL migration 0011 adds the
   restore-only field. Keep a binary that honors this field throughout recovery.
2. Apply ordered migrations and grants. Keep public ingress disconnected.
   Restore the route and payment credential material using private key custody.
   A journal record authenticates the frozen route. The database must also have
   the matching account, address and route-version rows. If those rows are
   absent, restore the missing enrollment state from a newer trusted backup.
3. Obtain a consistent export of the independent journal. Use its canonical
   UUID filenames in a private directory with mode 0700 and files with mode
   0600. The receiver remains append-only. The import reads the protected
   export and leaves its records intact.
4. Provision a read-only mint identity with the HOME owner. Use the claimant's
   fenced database configuration, original payment and route keys, and the
   matching handoff keys. Supply `mint-ca`, `recovery-mint-client` and
   `recovery-mint-token` through the credential directory. HOME must deny
   quote creation and claim requests with this identity.

## Preserve delivery eligibility

Retain the approved signer, alias and original cutoff for each owner alongside
the historical route versions. Compare them with the recovered database,
worker configuration and monitor scopes before restart. A reconstructed
payment must never receive a new automatic admission timestamp. In particular,
schema 28 omits zaps and rows without original delivery admission from the
automatic inbox view. Use the [guest recovery matrix](inbox.md#guest-recovery-gate-for-an-invitation-build)
to verify authorized manual recovery separately.
If an eligible owner cannot list and collect an unclaimed receipt, keep new
admissions closed, preserve the journal and obtain the missing authenticated
history. Do not move cutoffs or broaden inbox permissions to force a match.

## Reconcile and verify

Run the following for each protected export file using the agreement for the
isolated database and the file's original payment key ID. Record results in
protected incident evidence. A failed reconciliation returns a nonzero status
and leaves the record available for retry.

```sh
CAS_RECOVERY_IMPORT_FILE=/path/to/protected/export/OPERATION_UUID.json \
  /opt/cashu-address/current/cashu-address-server recover-record
```

The import verifies the sealed journal record, frozen quote commitment,
original BOLT11, authenticated payment hash and original settlement timestamp.
It accepts an expired original invoice as historical evidence. Replaying an
identical record is safe. A conflicting database row or a missing mint lookup
leaves the payment on hold. Resolve it against protected source evidence before
continuing.

When the mint reports issuance already occurred, the issue worker recovers the
original promises or holds the job. It cannot invoke the issuance endpoint for
that operation. Delivery waits for current proof states and uses only unspent
proofs from that same set. The original settlement timestamp, signer and
receipt terms retain the logical zap receipt ID. Keep already recorded database
receipts and acknowledgments where the backup has them.

Keep admissions paused while comparing the recovered database aggregates,
expected journal record counts, mint responses and privately held discrepancies.
Run the isolated issuance and delivery checks before requesting operator
approval. Missing predecessor registrations, missing historical keys, an
unverified mint contract, unresolved held payments and a competing writer
prevent activation. The application currently accepts one payment key ID per
running claimant. Plan and test historical-key rotation before using multiple
key epochs.

## Evidence and limits

The PostgreSQL integration drill restores enrollment into a separate database
namespace with empty finance tables, reuses the fsynced encrypted record and
queries a simulated mint that retained the original invoice and promises. It
checks authenticated journal tampering, a conflicting mint commitment, repeated
import, a missing-promise hold, original-proof recovery, a proof status outage,
partial-spend filtering and an identical zap receipt ID.

The drill establishes application behavior with disposable state. The recovery
point for finance requires a complete independent journal, the mint's retained
original state and matching credentials. Enrollment and publication continuity
also depends on the database recovery point. Measure elapsed recovery and
backup lag against the approved production storage on lg1 and HOME before
setting production recovery objectives.

For the pilot, use provisional drill targets of a verified off-host database recovery point within five minutes and an isolated restore through reconciliation within 60 minutes. Paid issuance requires complete recoverability through the independent journal and original mint state. A gap in either source holds that payment for reconciliation. Measure lag from the newest verified archived WAL and test the full restore with protected storage before accepting these targets as production objectives. Size backup scratch for the base tar, extracted base, WAL retention, and a separate recovery copy.

The independent physical replay drill in `tools/postgres/pitr-test.sh` sets up disposable PostgreSQL 16 clusters without TCP listeners, uses the CAS migrations, shuts down and moves the original cluster, and recovers through a copied base backup and archived WAL to a named target before issuance. Check the exact restored quote and queue totals, then verify a write is refused. The initial disposable run restored one synthetic paid 9-sat quote and its pending issuance job in about one second from local scratch. Storage encryption, offsite mount isolation, retention and live restore objectives remain host acceptance evidence.

The combined fixture runs with `tools/postgres/pitr-test.sh /usr/lib/postgresql/16/bin --journal`. It takes a physical backup and a named restore point after enrollment and before payment admission. It then settles and issues the synthetic payment through the simulated mint, preserving the append-only recovery record independently. After confirming the later WAL was archived, it stops and moves the source cluster, replays the backup to the earlier checkpoint, and verifies that PostgreSQL is paused and has no payment row. It resumes only the isolated fixture database to exercise reconciliation. Production recovery still requires the operator's writer-fencing and promotion procedure.

The combined fixture checks that tampered journal material and a conflicting mint commitment leave the restored database empty, while importing the same sound record twice creates one payment. A simulated missing-promise response leaves issuance on hold. When the mint returns the original promises, the fixture reproduces the original unspent proofs and verifies the original zap receipt ID. The final database has one paid row, one issuance, and zero pending issuance jobs. The simulated mint's issuance call count stays at one across the original and recovered runs. A local run on PostgreSQL 16.15 took about 24 seconds for the entire test, including taking and verifying the backup. This timing applies to the disposable fixture with one payment and a simulated mint.
