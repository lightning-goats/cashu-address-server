# Lightning Goats Cashu wallet

## Integrated wallet acceptance

Use the [versioned NIP-47 matrix](../docs/wallet-acceptance.md) for the integrated wallet. No particular client is required.

- [ ] Exercise two independent clients with NIP-44 v2, all six product methods including transaction history, and QR and same-device pairing.
- [ ] Verify one balance and one reservation writer across Send and app grants, including interruption and revocation.
- [ ] Keep standalone Free, a second invitation, authenticated agent access and public rollout separate. Historical native-device examples are optional.

### Automatic Lightning claims

To rehearse encrypted delivery, build the wallet with `WALLET_DELIVERY_RELAY`
equal to the relay used in the wallet's receive request. Set
`WALLET_DELIVERY_SIGNER_PUBKEY` for a build-time fixture, or set the public
`deliverySigner` in the same-origin wallet runtime configuration for an approved
deployment. The build's policy permits connections only to that relay origin.
Without an approved signer and a matching relay, the wallet continues to use
the signed inbox.

The unlocked wallet listens for CAS-signed encrypted deliveries, verifies the
receiving request and mint, and claims the locked proofs. Reopening the
wallet checks the relay's recent history and reconciles saved automatic
claims. Locking closes the connection. Unavailable, older, or unsupported
deliveries can still be claimed via the signed inbox. The browser uses its
existing encrypted vault and shared writer lock to prevent duplicate credit.

Use `CAS_WALLET_TEST_AUTOMATIC=yes` with the disposable wallet acceptance
runner to exercise automatic receipt and replay. Live rollout requires the
separate delivery worker, signer and relay approval.

The wallet creates independent spending and receive-transport keys in the
browser. The NIP-07 extension authorizes the account when creating,
restoring or unlocking a vault. CAS separately controls who can register an
address and who can view or claim each payment. The signer key, passphrase,
and wallet private keys stay on the client.

The wallet can register and claim Lightning payments through the enabled CAS
browser API. Enable `WALLET_AUTOMATIC_INBOX=yes` and the same-origin runtime
setting `automaticInbox: true` for the approved fixed-owner signed inbox.
The wallet opens an inbox session when the owner unlocks and polls only while
unlocked. Signed manual export remains available for recovery and compatible
wallets. See [wallet help](../docs/wallet-user-help.md) and the
[CAS browser contract](../docs/wallet-cas-integration.md).

### Scan and share payments

**Scan QR** opens the device camera from Home, Send or Receive. It also accepts
a saved QR image or pasted text. A BOLT11 invoice opens the Lightning review.
A Lightning address or its Lightning Address LNURL opens the amount entry.
A supported locked Cashu request from the configured mint and relay opens the
Cashu amount entry, and a Cashu token opens Import. Review and confirm to send.

Receive lets you show a QR for your Lightning address or reusable locked Cashu
request. A saved bearer token can be shown as a single QR or copied. Use the
copy-and-paste path for oversized or animated Cashu tokens. The camera stops
after reading a supported QR, closing the scanner, or leaving the page.

## Build and test

Use the lockfile with Node 26.15.1. Set the already approved
public owner key and receive relay in the build environment.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm test
WALLET_OWNER_PUBKEY="$APPROVED_OWNER" WALLET_RECEIVE_RELAY="$APPROVED_RELAY" npm run build
```

Review the static `dist/` output and its notices. Apply
`CONTENT-SECURITY-POLICY.txt` as an HTTP response header when serving it,
with HTTPS, no framing or third-party scripts, and no mutable unreviewed
assets at this origin. The production build uses the fixed apex and mint
origins. The test build writes to `dist-fixture/` with separate fixture
origins. Do not serve that directory on the wallet origin.

Set `WALLET_CAS_RECEIVE=yes` when CAS provides the reviewed browser API
for the wallet origin. Set `WALLET_MULTIPLE_ACCOUNTS=yes` to allow switching
local vaults with the browser signer. That setting does not change CAS
enrollment, admission or inbox ownership. With `WALLET_RUNTIME_CONFIG=yes`,
serve the pinned build's owner and relay as same-origin no-store JSON instead
of embedding them in the bundle. In that mode the bundle also requires
`multipleAccounts: true` in the same-origin configuration before it offers
local account selection. The default runtime policy remains owner-pinned.
Keep an older wallet build as a rollback for
legacy single-account data. Account-scoped vaults created by the successor
require the successor or an encrypted backup restore.

From the repo root, use the pinned Playwright and the [protocol test
checkouts and virtual environment](../docs/protocol-tests.md#reproduce).
The fixture uses PostgreSQL 18 by default. Set `CAS_TEST_PG_BIN` to the
PostgreSQL binary directory for a different local installation. CI uses
PostgreSQL 16.

```sh
wallet/node_modules/.bin/playwright install --only-shell chromium
CAS_PLAYWRIGHT_MODULE="$PWD/wallet/node_modules/playwright" CAS_WALLET_TEST_RECEIVE=yes \
  wallet/tests/run.sh /path/to/pinned-goats /path/to/patched-nutshell
```

The runner can also consume a separately verified exact-release executable
via `CAS_WALLET_TEST_BINARY`. It uses temporary sockets, only a disposable
mint, and loopback traffic. Its inbox adapter changes only transport for
NUT-07 observations to the scratch mint. The actual inbox authorization and
export code and disposable role remain in use.

By default the regression drops the successful swap response and recovers
with NUT-09 after reopening the vault. Set
`CAS_WALLET_TEST_SWAP_FAULT=before` to drop the first request before the
mint sees it and verify a byte-identical retry. Both runs check competing
tabs, duplicate imports, and encrypted backup restore.

### Recover a pending operation across wallet versions

Use a clean, disposable checkout of the previous public wallet at
`d8c81d773adf5c36e71adb4b8179f62922dbd905` for the cashu-ts 3.7.2 baseline.
From that checkout's `wallet/` directory build only the synthetic fixture.

```sh
npm ci --ignore-scripts --no-audit --no-fund
owner=$(node --input-type=module -e 'import {getPublicKey} from "nostr-tools/pure"; console.log(getPublicKey(new Uint8Array(32).fill(27)))')
WALLET_FIXTURE=yes WALLET_OWNER_PUBKEY="$owner" WALLET_CAS_RECEIVE=yes \
  WALLET_RECEIVE_RELAY=wss://relay.example.com npm run build
```

From the current repo root, use the same dependency and PostgreSQL setup
as above. The test reopens the synthetic IndexedDB vault with the new
bundle while an import is pending. Repeat with the fault set to `after`.

```sh
export CAS_PLAYWRIGHT_MODULE="$PWD/wallet/node_modules/playwright"
export CAS_WALLET_TEST_PREVIOUS_DIST=/path/to/previous/wallet/dist-fixture
CAS_WALLET_TEST_UPGRADE_AT=import CAS_WALLET_TEST_RECEIVE=yes CAS_WALLET_TEST_SWAP_FAULT=before \
  wallet/tests/run.sh /path/to/pinned-goats /path/to/patched-nutshell
```

With the verified synthetic issuer archive described below, also test
`CAS_WALLET_TEST_UPGRADE_AT=melt` and `CAS_WALLET_TEST_UPGRADE_AT=send`
with each value of `CAS_WALLET_TEST_MELT_FAULT` (`before` and `after`).
The send case restores the pending encrypted backup after closing the
old browser context. The runner checks that both bundles were served.
Service workers are blocked in this test, so browser cache transitions
still require a separate release check.

Set `CAS_WALLET_TEST_CAMERA=yes` with the direct Cashu or Lightning melt
fixture to exercise the payment routes using simulated camera frames in Chromium.

## Durability and custody review

- The encrypted IndexedDB snapshot includes keys, proofs, duplicate
  fingerprints and the pending swap. A Web Lock and an IndexedDB revision
  check coordinate writes within a browser profile. Proofs, clearing the
  pending plan and marking input fingerprints imported commit together.
- Before submitting a swap, persist the signed inputs and blinded outputs
  with their blinding factors. After interruption, query original input states
  and ask the mint for those outputs. All originals spent and all original
  outputs authenticated by DLEQ permits credit. All originals unspent and no
  restored outputs permits resubmitting the same plan. Mixed, pending, partial
  or unverifiable responses leave the operation held.
- Back up the encrypted snapshot to operator-controlled storage and keep the
  passphrase separately. Restore only into an empty profile. Backups are
  point-in-time snapshots. Establish independent custody, verify restore
  against the intended mint, and fence the old browser profile before
  resuming from backup. A stale copy can hold spent proofs or omit later
  credits. Browser storage eviction and loss of both passphrase and backup
  remain custody risks.
- Review the pinned dependency audit, release signing and static-origin CSP,
  the local owner check, and receipt handling on the approved browser.
  This source uses cashu-ts 4.15.0. Vaults, saved swap and melt plans, and
  mint JSON still use whole numeric sats. The SDK adapter rejects unsafe
  totals and reconstitutes amount objects only when the SDK needs them.
  Repeat the mint integration tests on the selected build before release.
  Complete trusted mint TLS/CORS and scoped mint/journal readiness checks,
  plus LG1's fixed-owner apex alias checks. The existing pilot continues on
  its pinned build during successor review.

## Disposable BOLT11 pay slice

The unlocked wallet can review a whole-sat mainnet-format BOLT11 invoice.
The review shows the invoice amount, Lightning fee reserve, mint input
fee and maximum total. Confirming stores the quote, exact selected
inputs and NUT-08 blanks with their blinding factors in the same
encrypted vault transaction before sending the melt.

A pending melt reserves its inputs across reload, browser lock and
competing tabs. Check payment reads the saved quote and checks proof
states. An unexpired UNPAID quote with all inputs unspent and no
restored outputs permits a separate retry of the same saved request.
A paid quote must show the invoice's payment preimage, spent inputs,
and change restored against the saved blanks. The wallet verifies the
change signatures, DLEQ, proof states and fee bound before atomically
replacing the inputs, recording the paid invoice, and clearing the
pending transaction. A held, expired, or inconsistent payment remains
pending for reconciliation.

The spend fixture adds three mint-facing browser requests to the existing
receive contract:

- `POST /v1/melt/quote/bolt11`
- `POST /v1/melt/bolt11`
- `GET /v1/melt/quote/bolt11/{quote}`

LG1 needs to verify those exact methods and paths with the wallet origin's
CORS before any live use. Keep the signed CAS and issuer releases independently
pinned.

To test the spend path, run the same browser fixture with
`CAS_WALLET_TEST_ISSUER_ARCHIVE` pointing to the verified HOME
`7994dcdda0d4` archive. Set `CAS_WALLET_TEST_MELT_FAULT` to `before`
or `after`. The fixture extracts and starts the exact issuer on scratch
state, forwards only the necessary local HTTP routes, and uses generated
fixture credentials and a simulated reserve. Both runs also exercise
the NIP-98 inbox receive path. There is no real Lightning payment.

## Restored vaults and bearer handoffs

After restoring an encrypted backup, resolve any saved operation first.
Then check proofs with the pinned mint before receiving, spending, or
revealing a handoff. The wallet removes proofs confirmed spent and keeps
the vault held if any returned state is pending or the result is
incomplete. The old profile must be fenced before restoring. Snapshots
taken before an operation can omit its change, later receipts, or a
bearer handoff. Proof-state reconciliation cannot reconstruct that
missing material or a paid-invoice marker. Save a fresh backup after
the wallet confirms each custody change.

A Cashu send shows the amount and the mint input fee for creating the
token. The wallet saves the exact swap plan before submitting it. A
successful swap commits the reserved handoff proofs and any change
together. Backups taken after saving a pending plan can recover it, and
backups taken after completion retain the exact handoff. The wallet
checks that handoff proofs are unspent before displaying the token.
Anyone holding the token can redeem it. The recipient may pay the mint's
input fee when redeeming.

## Lightning Address

Enter a whole-sat amount and an address served by a CORS-capable HTTPS
endpoint. Discovery and the callback run in the browser with credentials
omitted and redirects disabled. The callback invoice must bind the
original LNURL metadata and requested amount before the wallet opens
its normal BOLT11 review. Configure a space-separated list of HTTPS
discovery and callback origins in `WALLET_LIGHTNING_ADDRESS_ORIGINS`. The
same list is embedded in the wallet's request checks and CSP. The default
production list contains the Lightning Goats apex. Use a BOLT11 invoice for
other domains or endpoints that do not allow browser requests.

With exact-issuer melt testing enabled, the browser fixture also tests
Lightning Address validation, pending Cashu send backup/recovery,
byte-identical handoff after restore, recipient redemption, and
reconciliation of a pre-send backup. Set `CAS_WALLET_TEST_SWAP_FAULT` and
`CAS_WALLET_TEST_MELT_FAULT` to `before` or `after` for the respective
request-loss and response-loss runs. Set `TMPDIR` to a workspace scratch
filesystem if the fixture archive exceeds the default temporary quota.

Use `CAS_WALLET_TEST_RECEIVE=yes` and `CAS_WALLET_TEST_ACCOUNTS=yes` to
exercise integrated receipt and account selection. Set
`CAS_WALLET_TEST_MOBILE=yes` for the narrow mobile viewport and
`CAS_WALLET_TEST_SCREENSHOTS` to a local output directory for redacted screens.

## Clearing an expired unpaid payment

The operator must stop payment retries and close other tabs and restored
copies before confirming release. The wallet rechecks the same vault revision
under the writer lock. It matches the pinned mint, the saved quote and invoice,
and the exact inputs. It clears only the local pending marker after the mint
confirms every original input is unspent and restores no signatures or outputs
for the saved blanks. A restored vault still needs its normal proof check.

The quote status GET must return `Cache-Control: no-store` and
`X-Cashu-Issuer-Time: <Unix seconds>`. The issuer must set that value using the
same clock it uses to reject expired melts. Ingress must preserve the value,
prevent caching of the response, and expose the header to the approved wallet
origin through `Access-Control-Expose-Headers`. A browser clock or a proxy
`Date` header is insufficient. Exact issuer 7994 retains expired unpaid quotes
but does not emit this header. Reservations therefore stay held on the
existing deployment until the issuer and CORS contract is provided. The
dependent change is on the exact melt quote status route.

LG1's read-only probe found `Date` on the current public unknown-quote
response without `Access-Control-Expose-Headers`. Both melt POST preflights
accepted JSON headers with credentials omitted. Browser visibility of
`Date` on a successful quote GET remains unverified. Treat it as unreadable
on today's ingress and keep reservations held.

A staging variant may use `Date` from the pinned mint only if the successful
`GET /v1/melt/quote/bolt11/{quote}` response explicitly exposes `Date` to the
approved wallet origin. The value must come from the issuer clock that
enforces melt expiry. Verify that the proxy preserves it without substituting
its own time or serving a cached response. Verify the header from the browser
on a successful disposable quote with credentials omitted, including that
missing or unexposed `Date` keeps the reservation held. The current wallet
continues to require `X-Cashu-Issuer-Time`.

Run the disposable browser expiry check with the exact issuer archive and
`CAS_WALLET_TEST_MELT_FAULT=before CAS_WALLET_TEST_EXPIRY=yes`. The fixture
drops the first melt request before it reaches the issuer. Its loopback
transport maps the exact issuer's response time to the proposed header for
the positive case. It also exercises the current missing-header case and
checks that each denied release leaves the encrypted vault byte-identical.

## Install the wallet

Open the wallet in a supported browser. Open **Settings** and select
**Install wallet** when offered, or use the browser menu to install the
app or add it to the Home Screen. The wallet opens on **Home**, with
balance, **Send**, **Receive**, and recent activity. **Activity** shows
the full payment history. **Settings** contains account access and backups.

To pay another Lightning Goats user, open **Send**, enter their
Lightning Address and a whole-sat amount, and review the destination
and fees before confirming. The wallet pays through the configured mint.
Use **Pay a Lightning invoice** for BOLT11 or **Send Cashu** to export
a bearer token. A same-mint Lightning Address payment completes when the
receiving wallet claims the locked ecash. Automatic claims require a
configured delivery signer and an unlocked wallet.

Serve the manifest, both icons, the service worker, and the offline page
from the wallet origin. Serve the worker as JavaScript and the manifest
as `application/manifest+json`. The worker caches only a generic offline
message. Wallet code, balances, configuration, and payment data are
fetched or loaded by the wallet as usual. Opening, sending, and syncing
require a connection. Continue to keep a current encrypted backup.

For rollback after installation, serve `operator/retire-worker.js` in place
of `/wallet-sw.js` during the recovery window. Restore the predecessor wallet
shell. The retirement worker removes its offline cache and unregisters
itself while leaving wallet-origin IndexedDB and pending operations intact.

## Same-mint transfers

With the direct Cashu feature and its approved WSS relay enabled, **Send**
checks whether the entered Lightning Goats address has explicitly enabled
direct transfers for its current wallet. When it has, review the wallet debit
and estimated recipient credit before confirming. The wallet rechecks the
destination before swapping, locks the proofs to that recipient, and sends
the encrypted delivery. The other wallet claims it while unlocked. The sender
can retry a saved delivery without creating new proofs or a second transfer.

Cashu transfers use the same mint and need enough value to cover the receiver’s
input fee. If the address has no active opt-in, the wallet uses normal
Lightning invoice review when the mint permits it. The HOME issuer requires
external Lightning settlement for CAS invoices. A Lightning payment from a
different wallet remains available for recipients who keep their direct
request private.

For a local two-owner test, set `CAS_WALLET_TEST_DIRECT=yes`,
`CAS_WALLET_TEST_RECEIVE=yes`, and `CAS_WALLET_TEST_ACCOUNTS=yes` alongside
the pinned disposable issuer archive in `CAS_WALLET_TEST_ISSUER_ARCHIVE`.
The browser test uses a consent lookup stub and a local relay simulation.
Test the actual CAS consent endpoint separately against PostgreSQL before
enabling it.
