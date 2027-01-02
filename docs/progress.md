# Implementation checklist

**Next milestone** — Shane and Mitra each send one sat to the other via Direct Cashu with zero fees. Start with the [HOME agent prompt](planning/HOME-CAS-Mitra-Prompt.txt) and follow the [master goal and LG1 verification plan](planning/CAS-Master-Goal-Mitra.md). The live trial requires separate approval.

1. Bootstrap the organization repository, coordination issue and disposable development environment.
2. Pin and compare upstream code. Prove locked requests, direct mint issuance, NIP-17 delivery and redemption against disposable infrastructure.
3. Build registration, route versioning, invoice and zap handling, durable reconciliation, delivery and recovery as an end-to-end slice.
4. Run protocol, crash recovery, security, capacity and stock wallet tests. Produce pinned native artifacts and rehearse them with the lg1 and HOME mint owners.
5. Finish the membership milestones and gate activation on the operator's approval and deployment evidence.

## Integrated wallet acceptance

Use the [versioned NIP-47 matrix](wallet-acceptance.md) for the integrated wallet. No particular client is required.

- [ ] Exercise two independent clients with NIP-44 v2, all six product methods including transaction history, and QR and same-device pairing.
- [ ] Verify one balance and one reservation writer across Send and app grants, including interruption and revocation.
- [ ] Keep standalone Free, a second invitation, authenticated agent access and public rollout separate. Historical native-device examples are optional.

## Evidence

The [January 1 HOME handoff](planning/agent-handoff.md) records the exact
recovery and agent wallet candidates, isolated results and blockers for LG1.
The invitation and live payment gates remain open.

For independent installations, start with the [self-hosting guide](self-hosting.md).

### December 31, 2026 dependency refresh

The [fixture update](https://github.com/lightning-goats/cashu-address-server/pull/94),
[inbox source](https://github.com/lightning-goats/cashu-address-server/pull/93),
[server refresh](https://github.com/lightning-goats/cashu-address-server/pull/95)
and [wallet refresh](https://github.com/lightning-goats/cashu-address-server/pull/96)
landed in that order. The combined wallet and server revision is
`09169262fe68adab43b276b896c35076bb10b294`. The earlier entries below
describe tests on their original revisions. Source updates do not change
the deployed pilot or authorize payments.

- The [protocol fixtures](protocol-tests.md) now use Cashu Wallet 1.0.5,
  Lightning Goats `31fc04ef0462`, and Nutshell 0.22.1 with the project
  patches. The Spark SDK substitution is confined to building the disposable
  fixture. PostgreSQL, TLS, native mint, systemd and stock Android checks
  passed on the Rust upgrade. Cargo found no additional compatible updates.
  Nostr constrains faster-hex to versions below 2.2, Axum pins matchit
  0.8.4 and crypto-common 0.1.7 pins generic-array 0.14.7.
- The [browser tests](../wallet/README.md#recover-a-pending-operation-across-wallet-versions)
  exercised both sides of submission for imports, Lightning melts and
  Cashu sends. Each of the six runs reopened work saved using cashu-ts
  3.7.2 with 4.15.0. Synthetic tests also exercised encrypted restore,
  automatic claims, camera input, expiry and same-mint transfers.
  A separate NIP-61 fixture verifies encrypted history and charges.
  NDK Wallet still needs its older dependency graph in that fixture.
- For [static rehearsal builds](rehearsal-release.md), verify the Ubuntu
  musl packages, compiler and Rust target together. Compare the executable
  and packaged inventory from the exact revision selected for a release.
  The previous [dependency audit](dependency-audit.md) is historical.

### Earlier milestones

- [x] Public organization repository, default branch main, Issues enabled and a dedicated sibling checkout. [Deployment record](https://github.com/lightning-goats/cashu-address-server/issues/1)
- [x] Lightning Goats main pinned to `4c49683ca6365410a7d060e4f54a809577d525c3`. This matches the earlier review. HOME's older dirty checkout was inspected separately. Its HEAD is not a deployment pin.
- [x] Cashu Wallet v1.0.2 pinned to `46ae1d3b5565de29c23b3e030601566d12a37039`. The stock Android APK in an emulator generated the reusable locked request. CAS enrolled it and issued two same-amount payments while the emulator was stopped. Automatic wallet receipt and balance credit remain open. [Protocol test evidence](protocol-tests.md)
- [x] Reference HOME build script pins Nutshell 0.22.1 at `3ab0137b0c6b214cecc2f883be606a668ae74e60` with a separate Lightning Goats patch. Use the [current release pins](native-staging.md#current-lightning-goats-pilot) for the live issuer.
- [x] LG1 acknowledged the native deployment and verified rollback, route parity and service health. [Production handoff](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7636843951)
- [x] Direct issuance, delivery and redemption harness with disposable Nutshell and reserve fixture. [Protocol test evidence](protocol-tests.md)
- [x] Two signed native enrollments through local Nginx, two ordinary invoices and two distinct concurrent signed zaps, durable journal, locked issuance and redemption through disposable Nutshell. A concurrent copy of one zap reuses its original invoice. [Native CAS protocol evidence](protocol-tests.md#native-cas-payments-against-disposable-nutshell)
- [x] Disposable private mint interruption and inverse CAS outage with signed inbox access, reconciliation of reserve settlement after signed invoice expiry, and independent redemption. [Outage evidence](protocol-tests.md#native-cas-payments-against-disposable-nutshell)
- [x] Direct same-mint payment against the published wallet request with independent decoding, locked swap and redemption on the disposable mint. [Protocol test evidence](protocol-tests.md)
- [x] NIP-61 capability import verifies the enrolled author's signed kind 10019 and separate consent to share or hide the receiving details. [Wallet guide](wallet.md)
- [x] NDK Wallet and cashu-ts verified kind 9321 delivery and redemption through the disposable relay and mint. The fixture records the default NDK dependency's fee-bearing keyset incompatibility. [Protocol test evidence](protocol-tests.md#nip-61-client-run-with-a-disposable-relay-and-mint)
- [x] Rust claim preparation, NUT-20 signing, BOLT11 validation and recovery proof verification exercised against disposable patched Nutshell.
- [x] LNURL socket routing, authenticated claimant client and lost-response recovery verified with disposable adapters. [Private interface](private-api.md)
- [x] Recovery receiver verified for duplicate appends, conflicts, restart, and durable acknowledgment ordering on disposable storage.
- [x] Encrypted wallet publication and settled-zap receipt workers with durable same-event retries verified in the disposable payment fixture. [Publication](publication.md)
- [x] NUT-07 observation and aged gift refresh verified with partial, pending, spent and outage fixtures.
- [x] CAS replaces an evicted acknowledged gift after the fixture advances its refresh schedule eight days. Disposable Nutshell accepts one redemption. The independent transport fixture exercises the seven-day wallet subscription filter using signed timestamps. [Protocol test evidence](protocol-tests.md)
- [x] HOME scoped mint integration and off-host restore of the paired CAS and mint checkpoint. [Recovery evidence](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7634271680)
- [ ] Reconcile subsequent obligations before any production restore. Obtain independent backup freshness and route observations for automated monitoring.
- [x] PostgreSQL wallet binding and signed action tests cover replay, address ownership and concurrent route rotation. [Enrollment evidence](enrollment.md)
- [x] Enrollment HTTP contract and native Unix-socket smoke test in disposable PostgreSQL.
- [x] Payment journal, route freezing, late settlement, issuance leases and encrypted proof outbox verified against disposable PostgreSQL. [Payment state](payment-state.md)
- [x] Owner inbox API with fresh one-use signatures, partial export and throttled retry. [Inbox contract](inbox.md)
- [x] Optional dual-signed redelivery to a verified replacement inbox preserves the original spending lock and unspent proof set. [Inbox contract](inbox.md#verified-transport-recovery)
- [x] Portable encrypted proof export opened in offline Chromium and with the standalone opener. Recovered proofs redeemed once on disposable Nutshell. [Recovery procedure](inbox.md#portable-encrypted-backup)
- [x] Privacy and retention policy, with bounded expired-challenge cleanup and scoped database role tested in disposable PostgreSQL. [Policy and operator review](privacy-retention.md)
- [x] Source-backed architecture and threat model with deployment verification requirements. [Threat model](threat-model.md)
- [x] Lockfile and fixture advisory scan, native dependency qualification, and browser attribution review. [Dependency evidence](dependency-audit.md)
- [x] Signed browser setup, QR scan and render, opt-in pages, legacy NIP-05 preservation and inbox verified with disposable Nginx/Chromium. [Browser evidence](browser.md)
- [x] Optional bounded relay profile lookup and signer-approved kind 0 update export with explicit Lightning address replacement. [Browser evidence](browser.md#profile-lookup-and-signed-update)
- [x] Optional signed profile relay publication rechecks active ownership and current metadata before forwarding to configured write relays. [Browser evidence](browser.md#profile-lookup-and-signed-update)
- [x] Native service templates, scoped role checks, disabled-by-default ingress wiring, legacy preservation and admission pause verified in disposable fixtures. [Staging runbook](native-staging.md)
- [x] Native payment and journal replay fixture passes with the packaged PostgreSQL grants for web, claimant, inbox, delivery and signer. The fixture also verifies that those roles are denied reads outside their assigned duties. [Native CAS protocol evidence](protocol-tests.md#native-cas-payments-against-disposable-nutshell)
- [x] Native edge starts and recreates its restricted socket under a disposable service identity. The proxy group connects and an unrelated identity is denied. [Native socket evidence](native-staging.md#evidence-and-remaining-gates)
- [x] Per-source and per-destination invoice limits verified in the disposable primary and Organization ingress, with separate recovery and legacy routes. [Ingress runbook](native-staging.md#preserve-existing-ingress)
- [x] New invoice requests stop reaching a failing dependency after the admission breaker opens. Existing zap invoices and settlement reconciliation remain available. [Outage evidence](protocol-tests.md#native-cas-payments-against-disposable-nutshell)
- [x] Pinned native rehearsal packaging and bounded application capacity harness available. [Capacity method](capacity.md) and [release verification](rehearsal-release.md).
- [x] Read-only operator CLI reports aggregate queues, pending sats, proof observations, relay outcomes and database size through a dedicated database role. [Staging runbook](native-staging.md)
- [x] Private claimant liveness and sampled dependency readiness, plus expanded operator report and initial pilot thresholds. [Pilot monitoring](native-staging.md#private-pilot-monitoring)
- [x] Lost-host replay reproduced the original unspent proofs and zap receipt ID against a disposable PostgreSQL restore and simulated providers. [Disaster recovery runbook](disaster-recovery.md)
- [x] Disposable PostgreSQL 16 point-in-time recovery from a verified base backup and WAL to a paused, read-only target before issuance. [Disaster recovery runbook](disaster-recovery.md#postgresql-base-backups-and-wal)
- [x] Combined physical replay and encrypted journal reconciliation restored one payment, its original proof set and zap receipt on the fenced disposable instance. [Disaster recovery runbook](disaster-recovery.md#evidence-and-limits)
- [x] Signed native single-owner deployment and browser pilot. Private staged Android acceptance was waived for this pilot only. [Scope and pins](native-staging.md#current-lightning-goats-pilot)
- [x] Desktop and narrow Chromium tests on the deployed wallet files with simulated funds. Fresh and stale backup, receipt replay, automatic settlement, QR routing, keyboard and contrast passed. [Evidence and substitutions](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7637264456)
- [ ] Test the packaged inbox worker under positive export load with its production TLS requirements. [Earlier capacity evidence](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7634146774)
- [ ] Verify the physical Android signer, live metadata import, repeated offline address receipt and recovery independently. Browser and direct token transfers do not establish this.
- [ ] Observe first-time use on desktop and mobile and verify personal fresh-profile recovery when the operator resumes those checks.
- [ ] Verify one additional invitation on the selected signed release. [Isolated tests](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7635362788) cover two accounts. Keep production limited to one owner.
- [ ] Reconcile same-mint Lightning Address payments across interruptions before proposing activation. The existing Direct Cashu alternative requires separate recipient consent.
- [x] Free and Member application paths cover fixed-sat merchant orders, renewal, grace and owned aliases. Disposable fixtures cover both rails and Chromium covers the checkout view. [Membership guide](membership.md)
- [x] Opt-in signed renewal notices and the Creator preview cover separate prepaid terms, campaign aliases, scoped aggregates and CSV, and revocable OBS goal links. [Creator preview](creator.md)
- [x] Scoped signed settlement webhooks with durable retries, key rotation and revocation are available in the disabled-by-default Creator configuration. [Webhook contract](webhooks.md)
- [x] Organization preview covers renewable DNS proof, scoped administrators, recipient-signed bindings and a reviewed TLS vhost template. [Organization preview](organization.md)
- [x] Paid Organization terms and read-only automation scopes are available behind separate default-off switches. [Organization entitlements](organization.md)
- [x] Disposable application fixtures use the packaged PostgreSQL roles for membership checkout, Creator webhook delivery, Organization administration, and read-only automation. The fixtures retain separate synthetic merchant, webhook, and DNS integrations. [Membership fixture](membership.md)
- [ ] Verify the provisioned merchant, webhook host egress and matched Organization host acceptance.

## Reuse decisions

| Source | Approach | Verification remaining |
| --- | --- | --- |
| Wallet Android and iOS locked builders and listeners | Accept the compressed wallet P2PK key, NIP-17 transport and reusable request ID. Preserve these through delivery. | Signed stock device requests, automatic receipt on both platforms, wallet fees and deduplication. |
| Goats operator delivery and proof helpers | Adapt NUT-18 payload shape and NIP-17 transport. Use durable per-relay attempts for each envelope. | Exact wallet codec and independent relay/eviction fixtures. |
| Goats project quote and mint patches | Adapt stable quote creation and blinded output freezing. CAS needs independently provisioned authorization and a separate namespace. The project request and fee conversion endpoints have project-specific authority. | Disposable patched Nutshell issuance and restore. Separate HOME interface agreement. |
| Goats LNURL, zap and receipt handlers | Compare exact metadata commitments, request validation, receipt tags and signer boundary before integration. Reserve legacy names in collaboration with lg1. | Source comparison and route/receipt compatibility fixtures. |
| Goats collector and outbox | Adapt durable invariants to PostgreSQL and isolated application roles. | Failure injection and restorable off-host claim journal. |

The Android builder emits an amountless sat request with no mint restriction and
a P2PK lock of exactly kind and key. The Android listener filters gift wraps by a
seven-day lookback, deduplicates by envelope event ID and auto-claims for a known
mint when enabled. iOS also has a seven-day filter and a primary-key locked
builder. These are source observations.
