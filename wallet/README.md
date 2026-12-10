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
