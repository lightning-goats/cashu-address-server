# Self-hosting Cashu Address Server

Start with a disposable deployment and a test mint. This guide covers the
native CAS repository. A compatible external wallet can provide the locked
receive request. Hosting a web wallet is optional. The one-owner production
pilot and the two-owner rehearsal have different access controls. Check the
[implementation checklist](progress.md) before selecting a revision.

## 1. Decide who holds what

| Boundary | Responsibility | Recovery material |
| --- | --- | --- |
| Public HTTPS proxy and CAS host | Address routing, signed enrollment, invoice callbacks, PostgreSQL and workers | Database, WAL, scoped service credentials, route and delivery key history, release manifests |
| Independent journal | Acknowledge durable financial inputs before invoicing | Encrypted journal, commitments and recovery access |
| Mint and reserve operator | Payment settlement, locked issuance, proof state and backing funds | Paired issuer and reserve state, historical keysets and reconciliation records |
| Recipient | Sign settings and redeem locked ecash | Nostr signer access, wallet backup and all receiving keys still needed by old payments |

Read the [trust model](threat-model.md) and [privacy policy](privacy-retention.md).
A signer can authorize an inbox read. It cannot replace a lost wallet key.
A mint operator must support the [private CAS contract](mint-interface.md).
Verify the deployed adapter version, network, active sat keyset, fees,
idempotent issuance and recovery with that operator. A public mint URL alone
is insufficient. Use separate identities for claiming, journal append and
read-only recovery. Test denial from the ordinary web identity.

## 2. Pin the native release

Use a clean checkout at the reviewed full commit. Follow the
[build and signature procedure](rehearsal-release.md) for the pinned Rust
toolchain, musl wrapper and independently verified signing key. Verify the
archive, signed checksum, target and embedded commit before running it.
Keep the previous verified release. Record schema versions, grant file digest,
configuration revision and the compatible issuer and wallet builds separately.
An isolated rehearsal package still needs production review.

## 3. Prepare the namespace

For an address such as alice@addresses.example.org, use
https://addresses.example.org as the canonical origin. Inventory every
existing Lightning alias, cached callback and NIP-05 mapping first.
Run this synthetic example from the checkout root in a POSIX shell.
It writes review files in a fresh directory and never connects to a database.

```sh
(
  set -eu
  umask 077
  work=$(mktemp -d)
  printf '%s\n' '{"domain":"addresses.example.org","lightning_names":["legacy"],"nip05":{"names":{}}}' > "$work/manifest.json"
  python3 deploy/ingress/render.py "$work/manifest.json" "$work/rendered"
  grep -Fq '/.well-known/lnurlp/legacy ' "$work/rendered/legacy-map.conf"
  grep -Fq '/lnurlp/legacy/callback ' "$work/rendered/legacy-map.conf"
  grep -Fq "('addresses.example.org', 'legacy')" "$work/rendered/reserve-legacy.sql"
  cat "$work/rendered/manifest.sha256"
  printf 'Review files in %s\n' "$work/rendered"
)
```

The renderer requires at least one legacy Lightning name. For a new namespace
without legacy routes, review a separate ingress configuration before use.
Do not apply the sample reservation. For an existing site, compare the real
manifest with live responses, review the generated directory and SQL and keep
the manifest digest. A conflicting reservation must stop installation.

## 4. Configure an isolated instance

Start with [the role templates](../deploy/native/env/) from the selected build.
Replace all example hosts. Keep secrets in each unit's protected credentials.

| Setting | Choice |
| --- | --- |
| CAS_ORIGIN | Canonical HTTPS address origin shared by web and workers |
| CAS_MINT_URL | Public mint URL matching the wallet request and issuer |
| CAS_MINT_PRIVATE_ORIGIN and CAS_JOURNAL_ORIGIN | Private claimant destinations with verified TLS and scoped credentials |
| CAS_APPROVED_RELAYS | Reviewed relay allowlist shared by relevant units |
| CAS_SITE_BRAND | Use the default theme for an independent installation |
| CAS_BROWSER_LANDING_ORIGIN | Optional separate public landing site |
| CAS_BROWSER_WALLET_ORIGIN and CAS_WALLET_API_ORIGIN | Optional wallet link and API origin permission. Review each independently |

1. Follow the [native installation sequence](native-staging.md#set-up-the-application-boundary-on-lg1).
   Create service identities and PostgreSQL peer mappings, run migrations,
   then apply the reviewed role grants. Test both allowed and denied access.
   Apply the reviewed legacy reservations as the migration role before enrollment.
2. Configure claimant and inbox sockets and check proxy access and denial
   from an unrelated user. Keep enrollment, automatic inbox and public pages
   disabled initially. The private browser flag only changes presentation.
   Enforce scope at the API and proxy. Leave paid, Organization, webhook and
   feeder integrations outside the personal payment path.
3. Follow the [ingress procedure](native-staging.md#preserve-existing-ingress).
   Preserve the existing directory until the merged NIP-05 view passes parity.
   Verify TLS, host handling, cache exclusion, rate limits and log redaction.
   Check both callback and lookup paths. Exercise an admission pause while
   an accepted invoice is outstanding.

## 5. Prove receipt and recovery before opening access

Use a restricted test identity and disposable funds. Follow the
[external wallet guide](wallet.md) or [integrated wallet help](wallet-user-help.md).
Review the exact address, mint and receiving lock before signing. Confirm that
changing the signer or preview invalidates the action. Verify publication
consent independently for every offered discovery method.

Pay two equal invoices with the recipient offline. Include a signed zap in
the test suite. Reconnect, redeem and compare gross amounts, fees, net credit
and original proof state. Repeat delivery and require zero additional credit.
Rotate the receiving request and reconcile an outstanding invoice against
its original route. Record client versions and aggregate results only.

Run the [capacity checks](capacity.md) and rehearse [disaster recovery](disaster-recovery.md)
with a payment newer than the checkpoint. Fence old writers and reconcile
journal, issuer and reserve before reopening. Test recovery independently
of the deployment host. If reverting code would orphan a bound owner or an
outstanding payment, keep compatible workers and recovery available with
new admissions stopped. Never rewind the financial database to undo an upgrade.

## Private invitation variant under test

The following checks apply only to a candidate that implements the invitation
contract. The general ingress examples cover more features than a private
pilot. Keep enrollment closed on builds that lack the reviewed binding.

- Compare both complete triples across web, claimant, inbox and delivery.
  The incumbent uses `CAS_FIXED_FREE_OWNER`, `CAS_FIXED_FREE_ALIAS` and
  `CAS_DELIVERY_NEW_SINCE_UNIX`. The guest uses `CAS_INVITED_FREE_OWNER`,
  `CAS_INVITED_FREE_ALIAS` and `CAS_INVITED_NEW_SINCE_UNIX`. Reject missing
  values, reused owners or aliases, invalid epochs and mismatched monitors.
  Retain the original cutoffs through restart and recovery.
- For the matching invitation wallet, check the incumbent public key and the
  SHA-256 of the lowercase guest public key hex text against the private
  configuration. The disposable fixture sets `multipleAccounts`,
  `addressEnrollment` and `automaticInbox` true and `directCashu` false.
  The generic templates omit the invitation variables. Verify both account
  slots in monitoring. Switch the wallet
  runtime settings and shell together. Keep previous hashed assets reachable.
- Under `/api/v1/account/` allow only the onboarding POST paths
  `settings/challenge`, `settings`, `preview`, `challenge` and `route`.
  Preserve the canonical CAS origin, raw signed challenge query and request
  bytes. Reject redirects. Check same-origin setup without a web wallet
  and allow cross-origin preflight only for the approved wallet origin.
  Keep account limits shared. Exercise the separate inbox policy independently.
  For a fresh binding, review the signed settings response's
  `proposed_address` and include that exact value as `expected_address` in
  the signed write. For a rotation review the assigned address and current
  version. Reject a changed signer or stale preview. Verify assigned LNURL
  lookup separately from optional profile, directory and payment-page
  publication. Keep sharing and paid features disabled.
- Before reverting to a singleton, prove no guest binding or obligation exists.
  After binding, stop enrollment changes and new invoices while retaining both
  wallets, versioned routes, accepted callbacks, processing, inbox, journal
  and recovery. Test the hold through restart. Require a compatible two-owner
  rollback or stay on the held release.
