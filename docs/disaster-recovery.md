# Recover a lost CAS host

Recover first in an isolated PostgreSQL instance from the last verified database
backup or point-in-time restore. Preserve the old volume and the independent
encrypted journal. A database backup must include account, address, wallet route,
payment, publication and deduplication records. The independent journal covers
original financial inputs that may be newer than the recovered database.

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
