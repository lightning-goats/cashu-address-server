# Manual Cashu wallet candidate

This static wallet is for an owner-pinned browser pilot. It creates independent
spending and receive-transport keys in the browser. The NIP-07 extension
signs a fresh local owner challenge when creating, restoring or unlocking the
vault. That local check controls the wallet UI. Apex CAS must separately
enforce the approved owner and single alias at its enrollment and admission
boundary. Keep the legacy address until the authorized cutover.

Copy the wallet's reusable receive request into the existing CAS setup at
`https://lightning-goats.com`. Claim via the signed CAS inbox and manually
paste the export into the wallet on `https://wallet.lightning-goats.com`.
The wallet sends proof-state, swap and restore requests to the configured
mint. It has no automatic relay receiver and makes no cross-origin CAS API
requests. The social signing key stays in the extension. The wallet never
shares its private keys or passphrase with CAS or the mint.

## Build and test

Use the lockfile and a current Node 24 toolchain. Set the already approved
public owner key and receive relay in the build environment.

```sh
npm ci --ignore-scripts
WALLET_OWNER_PUBKEY="$APPROVED_OWNER" WALLET_RECEIVE_RELAY="$APPROVED_RELAY" npm run build
```

Review the static `dist/` output and its notices. Apply
`CONTENT-SECURITY-POLICY.txt` as an HTTP response header when serving it,
with HTTPS, no framing or third-party scripts, and no mutable unreviewed
assets at this origin. The production build uses the fixed apex and mint
origins. The test build writes to `dist-fixture/` with separate fixture
origins. Do not serve that directory on the wallet origin.

From the repo root, run the disposable Chromium test with installed
Playwright, PostgreSQL 18 on PATH, and the existing pinned Goats and patched
Nutshell checkouts and virtual environment:

```sh
CAS_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright \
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
  npm advertises an end-of-support condition for cashu-ts v3. Review the
  approved SDK version and repeat the mint integration tests before release.
  Complete trusted mint TLS/CORS and scoped mint/journal readiness checks,
  plus lg1's separate fixed-owner apex alias design. Keep production paused
  through review and explicit activation approval.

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

LG1 needs to verify those exact methods and paths with the wallet
origin's CORS before any live use. The wallet has no dependency on new
CAS pages, LNURL resolvers or new private HOME endpoints for this slice.
Keep the signed live CAS and issued mint releases independently pinned.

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
its normal BOLT11 review. Wallet CSP permits HTTPS connections for
discovery and callback. Mint requests still use the pinned mint.

With exact-issuer melt testing enabled, the browser fixture also tests
Lightning Address validation, pending Cashu send backup/recovery,
byte-identical handoff after restore, recipient redemption, and
reconciliation of a pre-send backup. Set `CAS_WALLET_TEST_SWAP_FAULT` and
`CAS_WALLET_TEST_MELT_FAULT` to `before` or `after` for the respective
request-loss and response-loss runs. Set `TMPDIR` to a workspace scratch
filesystem if the fixture archive exceeds the default temporary quota.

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
