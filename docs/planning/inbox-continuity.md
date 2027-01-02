# Automatic receipts during a two-wallet payment and rollback

**Isolated rehearsal for [#99](https://github.com/lightning-goats/cashu-address-server/issues/99), [#100](https://github.com/lightning-goats/cashu-address-server/issues/100) and [#91](https://github.com/lightning-goats/cashu-address-server/issues/91).** Keep the current pilot and the invitation hold in place.

Can the fixed owner still collect automatically while a second owner
uses a private MCP client, and can a pending manual claim survive removal
of agent access? This test uses the same two enrolled identities, browser
vaults, signed route consents, packaged CAS roles, PostgreSQL cluster,
issuer and backing fixture throughout. [Cold restoration](paired-rehearsal.md)
and the [positive-rate control](packaged-guest.md) remain separate checks.

## Reproduce

1. Use a private disposable home, unprivileged UID, only loopback and no
   production data, profiles, credentials or services. All browser names,
   including the canonical origins built into the wallet, terminate inside
   the fixture. The runner requires only `lo`. The browser maps the CAS,
   wallet and agent hosts to local TLS listeners and refuses unrelated DNS.
   Mint calls go through the inherited test socket to a disposable issuer.
   No system trust store or external host needs modification.
2. Verify both detached signatures with the independent native trust anchor.
   Follow [package verification and extraction](packaged-guest.md) and
   [the exact pins](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290512033)
   before using either archive. Use candidate `f3e59179cf5a` and restricted
   web fallback `6501293ce45b`. Prepare the patched issuer dependencies at
   Nutshell `3ab0137b0c6b214cecc2f883be606a668ae74e60` and
   [Goats #223](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c)
   as in [paired recovery](paired-rehearsal.md#reproduce-with-disposable-identities).
3. Follow the [gateway and SDK instructions](https://github.com/lightning-goats/cashu-address-server/blob/81ed158ead7d4281bff307b61f961eae4dd7f2c9/wallet/tests/offline/README.md#run-both-mcp-clients-through-the-packaged-listener).
   Use a clean checkout of the [#109 wallet](https://github.com/lightning-goats/cashu-address-server/commit/c879c868e716e261d8cd8d5858b2626131b05164)
   at `c879c868e716e261d8cd8d5858b2626131b05164`. For the earlier
   comparison use `81ed158ead7d4281bff307b61f961eae4dd7f2c9`.
   Preload a dedicated npm cache for the two lockfiles under `wallet`
   and `wallet/agent`. The test runs `npm ci --offline --ignore-scripts`
   from each archived directory, with no external dependency symlinks.
   Use Node 24, Chromium with Playwright 1.66.1, the TypeScript SDK
   1.32.3 and a separate Python SDK environment with MCP 1.26.0,
   httpx 0.28.1 and OAuthlib 3.3.1. The
   [verified extracted wallet archive](https://github.com/lightning-goats/cashu-address-server/pull/103#issuecomment-8291730162)
   at `cb7d1b6bf90460aa737cf23d73d3900691b9c1b2` supplies the unchanged
   MCP listener. Its original static build has automatic inbox disabled.
   This test builds two different static variants from the driver checkout.

Run the following from **this** test revision for each PostgreSQL major.

```sh
export npm_config_cache="$OFFLINE_NPM_CACHE"
export CAS_TEST_WALLET_ROOT="$DRIVER_C879C86"
export CAS_MCP_BUNDLE="$EXTRACTED_CB7D1B6"
export CAS_CHROMIUM="$ISOLATED_CHROMIUM"
export CAS_MCP_PYTHON="$TEST_SDK_VENV/bin/python"
bash tools/protocol-harness/packaged-guest.sh --inbox \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CANDIDATE/cashu-address-server" "$FALLBACK/cashu-address-server"
```

## Wallet assets

The [local HTTPS origin](../../tools/protocol-harness/pilot-assets.mjs)
builds both variants from archived source. It requires the exact inventory
before serving either. For each directory hash the sorted list of lines
`<lowercase SHA-256>  <filename>` with two spaces and a final LF per line.
The list covers static files including the CSP. Runtime JSON uses generated
identities, separate from each static inventory. Neither wallet variant
carries a native release signature.

| Variant | SHA-256 of inventory | SHA-256 of wallet.js |
| --- | --- | --- |
| #109 linked | `174b3adcdaf877d5fd9590db68677ba3dcb4370ca9ed4e60869ce496021bd364` | `a293e843627b81f8e8af2ee6809b7729c27292f0c91c7d2fdd43c13ced30ae5d` |
| #109 restricted | `0615efb803903d6a95dbbf49b1ec598616bc1834199619c04398df6474f10a3d` | `9362ff82a653c2cbee9b05dd32bcc83e6ba1e43ef17acfaf68f46cd5d3e3405f` |
| #107 linked | `85786d7ba489b8a34ab3cd7118e9bc4911f8bb36b6e636a66717a3b83ee01367` | `fb5b3bb8472f4625660e4cb8933ab7b1928829ee8dabcf832a1f6806e37ed1e7` |
| #107 restricted | `206522dd523726fd07bf498cf7a81affbc727b39a82f5cdb26b00d08ada05393` | `4b2974f5f441e10d68e90daf891027d02c2d7502692fb4870701b3996752c02c` |

These hashes supersede the two path-dependent frontend hashes from
`bc6f256`. That test linked dependencies from another checkout. esbuild
included that checkout path in source comments. The signed native
archives and the original #103 listener are unchanged.

Both use internal-only Direct, multiple accounts, signed delivery and
automatic inbox. Only the linked variant has the test bridge origin in
its script and CSP. The separate retirement worker has SHA-256
`2fbba7b6c4f392bf23d42ec56087c72d60e2f20c62f71d284378ba32909f0556`.
Use each build with its corresponding settings and policy. In production
the exact approved origin, certificate, identity, content, rollback set
and operator decision would all require independent verification.

## Packaged browser pair

To reuse the exact #109 browser files across capture, shutdown and
restoration, run the [offline builder](../../tools/protocol-harness/wallet_pair.py)
twice. Use a clean pinned driver, Python 3.12 or newer, Node 24 and the
offline cache above. Run unprivileged with only loopback. Use a private
output directory. Both output paths must be new.

```sh
python3 -IB tools/protocol-harness/wallet_pair.py build "$DRIVER_C879C86" "$OUT/first.tar"
python3 -IB tools/protocol-harness/wallet_pair.py build "$DRIVER_C879C86" "$OUT/second.tar"
cmp "$OUT/first.tar" "$OUT/second.tar"
export CAS_TEST_WALLET_PAIR="$OUT/first.tar"
python3 -IB tools/protocol-harness/wallet_pair.py extract "$CAS_TEST_WALLET_PAIR" "$OUT/check"
(cd "$OUT/check" && sha256sum --strict --check SHA256SUMS)
```

HOME's two uncompressed archives were identical, 2,846,720 bytes each,
with SHA-256 `e520d968e5696869d8f5670204dc23d5b5632b493c8d5f241783f40dc2f4b8cd`.
This is a pinned **unsigned** local rehearsal archive. The two static
directories each have 22 files including the matching browser policy.
The archive also contains the worker retirement script, license, source
pins and checksum list. It excludes runtime identities, configuration,
credentials, native executables and the MCP listener. Keep using the
separately pinned listener and SDK dependencies. No transfer of this
archive is part of the signed native handoff.

The driver verifies the archive before extracting any content and
checks both inventories again when serving the files. In HOME's negative
checks, a byte change, a truncated archive and appended data all failed
before creating the target. An existing directory was refused. Unset
`CAS_TEST_WALLET_PAIR` to compare with the separate source build.
New synthetic settings belong to the matching variant and the same
two owners across recovery. Never use these files at a public origin.

## What HOME observed on PostgreSQL 16 and 18

The [browser test](../../tools/protocol-harness/pilot-inbox.mjs) uses one
legacy fixed-owner vault and one account-scoped guest vault. Both opt in
with separate signed routes. Three fixture receipts of 15 sats each
fund the exercise before the round trip. The fixed owner's ordinary
receipt is the only one eligible for automatic collection. Its zap stays
unspent. The guest's ordinary receipt remains uncollected until **after**
the payment and revocation. Its presence cannot fund the return.
This test requires the current fixed-owner boundary. Automatic collection
of a new ordinary guest payment in the [invitation matrix](../inbox.md#guest-recovery-gate-for-an-invitation-build)
remains open.

| Checkpoint | Fixed / guest spendable | Cumulative swap inputs in sats |
| --- | --- | --- |
| Two automatic polls, one credit, guest automatic session refused | 15 / 0 | 15 |
| Ordinary Send, read-only receipt verified by both SDKs | 14 / 1 | 17 |
| Return to the verified address, revoke and disconnect | 15 / 0 | 19 |
| Signed manual claim, reply lost after commitment | 15 / 0 plus 15 pending | 34 |
| Reopen under restricted settings and restore original outputs | 15 / 15 | 34 |

Each checkpoint [reconciles the issuer and simulated reserve](../../tools/protocol-harness/pilot_inbox.py).
Require 45 sats backed and 45 outstanding, zero fees, zero outgoing reserve
attempts, no pending mint inputs or melt quotes, three original issuances,
and matching spent and signed output identities. Only four of the six swaps
belong to Direct. Two encrypted gifts each reach the recipient twice.
The two histories must agree on both distinct receipt references. Separate
read and return authorization use the private listener. A one-use local
allowance enables the Python SDK return. The TypeScript client retains
read access only. A retry or a new ID must never create another debit.

## Two pages of signed receipts

Use the #109 driver and the same command with `--inbox-pages` in place
of `--inbox`. Allow several minutes per run. The real browser uses
its normal pacing and the packaged nginx limits. This checks progress
through a backlog. It cannot predict LG1 throughput.

1. Start with the three HTTPS receipts above. Populate 53 more ordinary
   fixed-owner payments through the disposable native web socket, with
   the same claimant, journal, issuer and simulated backing. Capture the
   exact original proof sets by signed manual export for comparison.
   Leave both the guest and zap uncollected. There are 56 issuances
   backed by 840 test sats and 54 eligible operations on two pages.
2. The local status fixture reports the newest four complete proof sets
   as pending once. Require four deferrals and no partial credit. The
   browser test supplies a single HTTP 429 on the export after the first
   deferral. Browser listing and collection use signed-session HTTPS
   with the packaged CAS services. No server limit changes.
3. Check every original input and signature at the mint. Reach all 50
   other eligible receipts, including four on the second page, before
   revisiting the first four. Require the exact 54 credits, continued
   polling without duplication and full history in the Activity view.
4. Require 810/0 → 809/1 → 810/0 through Send and private MCP. Revoke
   before starting the manual claim. Apply the same rollback procedure
   below. Require 810/15 after the manual restoration, 15 still unspent
   in the original zap and no new issue. Check all 59 swaps and 829 sats
   of cumulative swap inputs against the spend witness. Require 840
   backed, 840 outstanding, zero fees and zero outbound attempts at
   every financial checkpoint.

Both PostgreSQL 16 and 18 passed with #109. At the first four poll
responses the cumulative export counts were 0, 46, 50 and 54. A later
attempt to collect a spent receipt after the restricted restart returned
409. The count stayed at 54. The grant remained revoked. Each browser
showed both Direct entries, and restoring the guest claim returned all
four original outputs even with a reordered request.

One separate `--inbox` run on 16 exceeded the test gateway's five-second
listener startup wait during concurrent test runs. It stopped before
Direct. The unchanged test passed with fewer concurrent jobs. Run the
browser drills one at a time when measuring availability separately.

## Rollback sequence and limits

1. Interrupt the manual claim after the mint commits. Require a pending
   credit with zero guest spendable. Lock the wallets, close the clients
   and gateway. Check the browser cached only the generic offline page.
   Disconnect the browser and verify no controls on that page. Reconnect
   to the locked shell, serve the retirement worker and check both workers
   unregister and caches clear. Preserve both local databases.
2. Stop the packaged writers with new admission paused. Keep schema 31,
   both owners, both consents, original receipts and the compatible #104
   inbox. Run the #102 web fallback with enrollment and Direct resolution
   disabled and the claimant stopped. Require denial of new registration,
   guest LNURL and Direct lookup. Never roll back to a one-owner database.
3. Cross the two sets of runtime settings and static files in both
   directions. Each must refuse to open. Open the correct restricted pair
   without a bridge. Require both histories, the pending claim, a refused
   automatic guest session and no repeat export of the spent fixed receipt.
4. Use the existing recovery control. Match every original blinded message,
   keyset, amount, issuance index and signature against the committed swap.
   The SDK can request recovery in a different order. Associate each reply
   with its original blinded message. The observed four signatures matched.
   Require zero further swaps, duplicate credits, grants or reservations.

This is a two-owner continuity check with local OAuth, signer, delivery
relay and reserve fixtures. The browser profiles remain on disk or in
memory in the same test contexts during the switch. Use the separate
[encrypted restoration drill](paired-rehearsal.md#combined-browser-recovery)
for fresh profiles after a crash. For six restores against the original
bindings after loss of the post-admission database, use the
[historical wallet rehearsal](historical-wallets.md). For ordinary Send
in both directions, offline replay and spending recovered change, use the
[full-value exercise](full-value.md). No check here establishes a current
production recovery cutoff, LG1 verification, an authorized zero-rate
funding source or an attended client result. Stop at any discrepancy.
Report only aggregate results and artifact pins.
