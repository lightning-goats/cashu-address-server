# Cashu Address Server threat model

This model covers the native deployment prepared for Lightning Goats, the application source and shipped templates through `1d4df4cd2a1870b4453d799112d2a0fbfaeeb151`, and disposable test evidence. The effective lg1 and HOME configurations and stock-wallet behavior still require acceptance. Each failure scenario describes a risk to verify.

## System and assets

```mermaid
flowchart LR
    Payer --> Nginx
    Recipient --> Nginx
    subgraph LG1[lg1]
        Nginx -->|Unix socket| Edge[CAS web]
        Edge -->|Unix sockets| Services[Claimant and inbox]
        Services --> DB[(PostgreSQL)]
        DB --> Workers[Delivery and receipt workers]
    end
    Services -->|Private mTLS and scoped credentials| Mint[HOME mint adapter]
    Services -->|Encrypted append| Journal[Independent recovery journal]
    Workers -->|Encrypted gifts and signed receipts| Relays[Nostr relays]
    Relays --> Recipient
    Recipient -->|Redeem locked proofs| PublicMint[Public mint]
```

A payer resolves a Lightning address through Nginx on lg1. CAS looks up the payable address, freezes the matching wallet route and claim inputs in local PostgreSQL, and obtains the invoice from the HOME mint adapter. The claimant records authenticated settlement and requests signatures for recipient-locked ecash. Separate workers publish encrypted wallet gifts and, for eligible zaps, signed receipts. The recipient uses their wallet spending key to redeem through the mint. The independent encrypted recovery journal preserves the original claim inputs across total loss of lg1. Direct wallet payments may bypass CAS entirely. [Payment state](payment-state.md) · [Publication](publication.md) · [Lost-host recovery](disaster-recovery.md)

| Asset | Required property |
| --- | --- |
| Address and immutable route version | Public resolution and invoice admission bind the intended owner and spending lock. A later route change, suspension, or entitlement expiry preserves the original paid obligation. |
| Quote, blinded outputs, and signatures | The quote, amount, payment hash, mint keyset, ordered blinded outputs, and paid observation stay bound to one operation. A retry or restore converges to the same proof set or leaves work on hold. |
| Recipient keys and private proof data | The wallet holds its spending key. CAS protects its copies of claim inputs and proof data and requires the frozen owner's signature before inbox export. Proofs remain P2PK-locked when delivered or exported. |
| Signer and service credentials | The receipt signer, delivery signer, claimant, merchant and webhook workers use their own authority. The deployment must grant mint and signing authority by service identity even when services share a WireGuard source address. |
| Settlement and recovery evidence | Proofs, receipts, payment deduplication and alias ownership survive failures. Returning to service requires verified independent storage, recovery keys and a single authoritative financial writer. |

The model assumes a remote payer can send arbitrary public requests, an enrolled user can sign as themselves, and a public relay, DNS response, webhook endpoint, or recipient client can behave unexpectedly. Account-key compromise grants that account's legitimate signing authority. Wallet spending-key compromise can enable spending existing locked proofs. Compromise of root or the host kernel can cross same-host service boundaries. Host administrators and authorized release maintainers control the software and configuration they install. The HOME mint and reserve remain trusted for their own custody, settlement, keysets and issuance.

## Trust boundaries

| Boundary | Controls in source and templates | Deployment evidence needed |
| --- | --- | --- |
| Internet to Nginx to CAS | Explicit route locations, reserved legacy names, canonical callback host and scheme, per-source request limits, per-destination invoice limits and limits on signed API bodies. Callback and signed account locations suppress request logs. CAS binds a restricted Unix socket and the web unit uses only the Unix address family. Readiness and aggregate operator reports are private. [Ingress](../deploy/ingress/server.conf#L4) · [Rate limits](../deploy/ingress/http.conf#L3) · [Socket bind](../src/main.rs#L753) · [Web unit](../deploy/native/systemd/cas-web.service#L9) | Review the complete effective vhost, front proxies, group memberships and log forwarding. Test legacy routes, Host handling, real proxy identity, and unrelated-user denial after restart. |
| Signer and browser to account or inbox | NIP-98 binds signed operations to the configured canonical URL, method, fresh challenge and exact body. The account update checks suspension and route version. The inbox matches the payment's original owner, domain and operation and checks current mint proof state. Replacement delivery needs both the account signature and transport signature and retains the original lock. The site uses same-origin scripts, a restrictive CSP and no-referrer and no-store headers. [Enrollment](../src/enrollment.rs#L281) · [Signed event verification](../src/enrollment.rs#L538) · [Inbox export](../src/inbox.rs#L292) · [Transport replacement](../src/inbox.rs#L371) · [CSP](../src/site.rs#L77) | Verify the served asset revision and stock device signer flow. Test separate recipients, lost-device recovery and source origin. Policy cannot protect a user who authorizes a harmful action or loses the original spending key. |
| lg1 application roles to PostgreSQL | Separate peer identities and grants limit tables, columns, publication kinds and maintenance functions. Address ownership and route versions are protected by database triggers. The claimant and delivery share the delivery handoff key with the inbox. The signer uses a different handoff key. The migrator and database owner have wider authority. [Roles](../deploy/native/roles.sql#L4) · [Peer rules](../deploy/native/pg_hba.conf.example#L1) · [Immutable history](../migrations/0001_enrollment.sql#L27) · [Publication keys](publication.md) | Inspect active roles, grants and row policies after migration. Verify that socket and filesystem permissions agree with runtime identities. Preserve database owner access as an operator-only trust boundary. |
| Claimant to HOME mint and independent journal | The private HTTP client requires HTTPS, a configured CA, client identity and bearer, and disables redirects and proxy inheritance. CAS obtains journal acknowledgment before returning an invoice, binds the response to the operation and BOLT11 policy, and polls for matching settlement. On issuance, the worker restores original blinded promises first and verifies complete, ordered evidence before committing proofs. The journal receiver binds durable records to an operation and digest. [Private client](../src/provider.rs#L53) · [Admission and settlement](../src/quote.rs#L133) · [Restore before issue](../src/quote.rs#L217) · [Journal append](../src/recovery.rs#L105) | HOME must enforce route and identity authorization separately for mint and journal. Verify revocation and denial using the ordinary lg1 edge identity. Check the real trust anchor, DNS, tunnel routes, off-host storage and fsync behavior. |
| Outbound workers to public services | Relay publication checks DNS results before dialing and verifies TLS for the requested hostname. ACKs bind to the outgoing event ID. Webhooks require a configured hostname, pin validated public DNS answers, and disable redirects. Organization TXT validation uses a configured resolver and checks the response owner. Settlement hooks disclose minimal data by default. Host-level egress rules remain independent of application checks. [Relay](../src/relay.rs#L43) · [Webhook destination](../src/webhook.rs#L20) · [Pinned webhook connection](../src/webhook.rs#L111) · [DNS](../src/organization/dns.rs#L101) · [Event data](webhooks.md) | Verify IPv4, IPv6, DNS and proxy policy from the real units. Confirm that outbound workers cannot reach private tunnel destinations or privileged sockets. Review allowlists and the webhook receiver's verification and deduplication. |
| Membership and Organization administration | The merchant adapter handles separate checkout operations. CAS compares the stored checkout binding, rail, amount and settlement reference before crediting. Organization DNS ownership, signed permissions and expiring tokens scope control and read access. Financial history fixes the owner after assignment. Membership and webhooks supply no feeder actuation authority. [Merchant reconciliation](../src/membership.rs#L516) · [Domain and recipient state](../migrations/0015_organization_domains.sql#L10) · [Automation authorization](../migrations/0016_organization_entitlements.sql#L48) | Confirm live merchant scope, signer/public-key custody, configured plan switches, domain certificates, and cross-tenant denial before enabling optional features. Verify any downstream consumer applies its own independent authority rules. |
| Release and disaster recovery | The release build archives an immutable Git revision, includes toolchain/dependency evidence and generates a SHA-256 manifest. Restore starts isolated, replays verified database and WAL, reconciles with the authenticated journal and original mint, and fences stale writers. The disposable combined drill reproduces original proofs and the zap receipt without replacement issuance. [Release verification](rehearsal-release.md) · [Physical restore and journal drill](disaster-recovery.md#evidence-and-limits) | Verify the exact signed revision, candidate checksum, release owner, rollback compatibility and target platform. Confirm off-host failure-domain separation and demonstrate fencing, read-only mint access and protected key restoration. |

## Priority failure scenarios

| Priority | Scenario and impact | Expected safeguard and remaining evidence |
| --- | --- | --- |
| Critical | Financial state diverges across restart, incomplete restore or an overlapping writer. A payment could be misbound, obligations could be lost, or an already accepted mint request might be repeated unsafely. | Restore original outputs, require verified mint evidence and lease ownership, and hold uncertain operations. The disposable physical drill exercises one simulated paid operation. Validate storage loss and sole-writer fencing with the staging HOME adapter. [Lease and commit](../src/payment.rs#L788) · [Recovery procedure](disaster-recovery.md) |
| Critical | A claimant or mint trust boundary fails. Unauthorized use of mint or journal authority can change financial obligations or prevent recovery. | Separate identities, tightly scoped routes, protected application credentials and authenticated recovery artifacts. Host and mint owners must show effective denial and confirm revocation with pending claims. [Private contract](private-api.md) |
| High | An account, a route or a recipient binding changes around admission. A payment may reach an unintended spending key or private history could be exposed across accounts. | Verify a current signed change, freeze the original owner and route in the journal, and require the original owner for inbox access. Demonstrate payer resolution, two recipients and a route change through the actual staging entry points. [Route freezing](../src/payment.rs#L279) · [Inbox contract](inbox.md) |
| High | A recorded callback, private proof set, or local recovery backup leaks through logging, caching, or another reader. Payment relationships and recovery data may be exposed. | Protect handoffs and export responses, use role-scoped access, redact query logging, and keep the backup code separate. Test staging logs and backup access together with the operators' retention policy. [Privacy policy](privacy-retention.md) · [Ingress redaction fixture](../tools/ingress/test.sh#L83) |
| High | An upstream outage, relay eviction, or exceptional admission load delays issuance and delivery or disrupts legacy routes. | Bound source traffic, requests to each destination, and concurrent quotes, separate ingress routes and workers, hold aged delivery on uncertain proof state, and replay original outputs after recovery. Measure per-destination contention, backlog drain and remaining headroom on lg1. [Claimant admission](../src/lnurl.rs#L402) · [Delivery refresh](publication.md) · [Capacity](capacity.md) |
| High | Malicious or stale outbound service data reaches a privileged destination or causes incorrect publication. The worker may expose identifiers, consume capacity, or misstate settlement. | Keep egress limited, bind responses to their expected targets, and check invoice and zap commitments before signing. Exercise actual staging egress policy and verify recipient-observed settlement and relay behavior. [Zap signer](../src/publication.rs#L220) · [TLS fixture](../tools/webhook-tls/test.sh) |

Severity depends on the required authority and the real blast radius. Loss of the ability to reconcile accepted funds, wrong-recipient issuance and unauthorized mint capability carry the highest consequences. Disclosure of a public profile field with recorded consent has a different impact from disclosure of private payment or proof records. A relay acceptance, proof-state observation and stock-device receipt are separate observations. Use the [implementation checklist](progress.md) and [deployment issue](https://github.com/lightning-goats/cashu-address-server/issues/1) to record current evidence and operator acceptance.

## Private invitation review supplement

The baseline above predates the two-owner rehearsal. Treat every item below
as a release check for that candidate. The public source and a one-owner
installation do not establish two-owner support.

- **Assignment substitution.** Bind each signer to exactly one approved name.
  Reject duplicate names, swapped owners, third identities and stale route
  versions at the server. Require the exact address reviewed before signing.
  Test two sessions sharing one browser. A wallet-side owner hash is a UI
  filter, never authority to read, enroll or spend. Do not recycle a slot
  after registration, even when the visible queue is empty.
- **Browser supply chain.** The wallet host can serve changed scripts on a
  later visit. A compromised worker or device can read unlocked proofs,
  alter a destination or retain cached assets. Encryption at rest cannot
  protect an unlocked wallet from code executing in its origin. Check
  release hashes, cache contents and update behavior. Exclude payment data,
  runtime settings and inbox responses from offline caches.
- **Session theft.** A stolen automatic inbox bearer can expose operations
  and locked proofs within its scope. Keep it in unlocked memory and out of
  logs, persistent storage and service worker caches. Verify idle and absolute
  timeouts, lock, account change, process restart and removal of authorization
  using the [session contract](inbox.md#fixed-pilot-automatic-fallback).
  Clearing the browser does not invalidate a stolen copy. When revoking access,
  fence session creation and invalidate existing sessions on every replica.
  Check the old bearer is refused before reopening.
- **Lost or misdirected recovery.** Test a checkpoint older than an unclaimed
  guest payment and a zap. Require authenticated evidence of the original
  recipient, name, route and admission boundary before manual recovery.
  Reject cross-owner access, stale cursors and claims outside the approved
  interval. Never turn restored history into fresh automatic deliveries.
  A balanced journal alone cannot prove that the wallet can collect.
