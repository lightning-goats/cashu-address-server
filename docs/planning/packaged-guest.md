# Packaged guest recovery and restricted fallback

**Isolated only.** No change to a live pilot, policy or issuer is approved.
Use this with [the admission contract](guest-recovery.md) and
[the release verifier](../rehearsal-release.md). Retain negative results.

## Independent handoff

The build host needs Rust 1.101.0 including its musl target, the three pinned
musl 1.2.6-1 packages, GNU tooling, the native x86_64 GCC, dpkg-deb and
the locked Cargo cache. Use a clean checkout, umask 022 for release builds,
and separate clean output and build directories for each build. Pin both the
candidate and a previously reviewed schema-compatible fallback. Build each
using that revision's release tooling. Record the compiler and archive
digests independently. HOME's reference is an isolated build. A local
test signature does not confer operator trust.

The verification host only needs the **verified packages**, committed
harness, PostgreSQL 16 or 18 including matching backup tools, Python 3.11
with the disposable mint dependencies, git, OpenSSL, nginx, OpenSSH and
age. It needs no Rust, C compiler or access to a live device. Use approved
artifact custody. Verify a trusted signature, source and exact checksums
independently **before extraction**. Never import settings or credential
files from a pilot.

Prepare the disposable environment as described in the
[protocol harness](../protocol-tests.md). The helper for installing the
venv is pinned to the older reference checkout. This test builds its own
throwaway mint tree from Git objects at Nutshell
`3ab0137b0c6b214cecc2f883be606a668ae74e60` and Lightning Goats
[`43b57eb`](https://github.com/lightning-goats/lightning-goats/commit/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad).
It applies that revision's patches including the new input-fee accounting,
then the existing CAS test namespace adapter. It does not use an installed
issuer. Keep the two Git checkouts clean and disposable. Use the approved
candidate and fallback executables at the roots of their unpacked bundles.

Run in an unprivileged offline namespace with loopback as its only interface,
a private temporary home and no service configuration. From the candidate
source checkout use

```sh
bash tools/protocol-harness/packaged-guest.sh \
  "$GOATS_43B57EB" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CANDIDATE/cashu-address-server" "$FALLBACK/cashu-address-server"
```

The wrapper checks both extracted inventories and reports both versions.
Check the returned versions against the independently supplied pins. On
failure stop, retain the aggregate stage and line numbers, and start again
with fresh synthetic identities. Do not copy credentials, SQL
row contents, journal files, request headers, signed events or proof data
into a report.

## What to verify

- Use the packaged schema, role grants, nginx HTTP and server policies,
  journal, web, inbox, claimant and `recover-record`. The issuer adapter
  checks mutual TLS roles separately for journal, claim and recovery.
- Bind and pay the existing owner first. Take a full physical backup before
  binding the guest. Reject an unauthorized owner and an incorrect alias.
  Bind the guest and back up again before either guest payment. Verify each
  complete backup with streamed WAL and `pg_verifybackup`.
- Confirm admission pause refuses a callback. Admit one ordinary request
  and one signed zap for the guest. Rotate the route before settlement.
  Capture and encrypt independent binding history, pin the digest and sign
  it with a disposable key. Record the original proof sets privately.
- Stop the original PostgreSQL and CAS processes before opening a restored
  copy. Exercise both physical backups in sequence. Recover a missing
  binding or finish the exact historical prefix. Keep the guest inactive.
  Refuse a conflicting suspension, stale policy, missing witness, wrong
  digest, unsigned archive, duplicate import and disconnected mint.
- Reconcile the same records repeatedly through the lookup role. Require
  three original issuances including the incumbent, no fresh issuance,
  no runnable guest delivery, automatic claim or zap publication, no
  outgoing reserve payments and unchanged locked outputs.
- Stop the claimant and web process. Run the separately built web fallback
  from [#102](https://github.com/lightning-goats/cashu-address-server/pull/102)
  at `6501293ce45b1477cb5a1e5fe4780af2f2f2f0fd`, retaining the candidate
  inbox and schema. Remove the claimant upstream and enrollment, Direct
  discovery, delivery and receipt workers. Verify new admissions fail and
  signed list and export still work for each owner. Reject cross-owner
  access, a wrong CA, pending or incomplete proof states and spent proofs.
- Redeem each guest set once under the historical key. Reject the rotated
  key and any duplicate redemption. In this positive-rate recovery control
  15 gross becomes 14 net twice. The zero-cost Direct trial is separate.

## Local proof-status transport

The default inbox still uses the configured public HTTPS mint with WebPKI
and public-address DNS restrictions. A co-located operator can explicitly
select `CAS_INBOX_STATUS_SOCKET` and mount the single public CA certificate
as credential `inbox-status-ca` in the inbox only. The endpoint must be an
absolute canonical Unix socket with no permissions for others inside a
restricted, group-nonwritable directory. Serve only the configured mint's
HTTPS NUT-07 path, authenticating the original hostname. Never mount the
full issuer socket or grant mint, claim, recovery or reserve credentials to
the inbox. Keep access to the listener and its CA under independent operator
control. The transport has no DNS fallback, proxy, redirect, automatic
retry or bearer credential. Neither the delivery worker nor public clients
select this local transport.

In the rehearsal an ephemeral status-only TLS bridge forwards to a local
Nutshell instance. The tests use a disposable reserve, simulated settlements,
one surviving issuer and journal and disposable software signing identities.
They establish PostgreSQL recovery with the original issuer available.
They cannot establish a paired recovery of all financial stores, continued
public service, live issuer state, trusted signing, production approval or
independent verification. The restricted fallback keeps collection possible
while admission is closed. It is not a full-service rollback.
