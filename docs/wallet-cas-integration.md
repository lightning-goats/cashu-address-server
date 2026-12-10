# Wallet and address service

The web wallet owns the vault, spending and transport keys, and local activity
history. CAS owns Lightning Address registration and the payment inbox. For
Lightning Goats, the wallet runs at `https://wallet.lightning-goats.com`.
`https://cashu.lightning-goats.com` is the landing page and
`https://lightning-goats.com` is the address service origin for the
`@lightning-goats.com` namespace. The latter origin appears in signed CAS
challenges. The wallet needs both the CAS origin and the mint origin as separate
settings.

## Registration from the wallet

1. Ask the browser signer for the active Nostr public key and show the account
   the user will authorize. Unlock the vault for that account on the wallet
   origin. If the signer switches keys, stop the action and ask the user to
   select or unlock the corresponding vault.
2. Build the reusable locked receive request from the existing wallet spending
   public key and transport identity. Preview the request at
   `POST /api/v1/account/preview` and compare the returned fingerprint with
   the local value. A preview never approves a route.
3. Read `POST /api/v1/account/settings` with a signed challenge to recover the
   current address and route version. Show the selected wallet and any proposed
   public disclosure before signing. Send an explicit first-time registration
   only when settings confirm there is no address. Keep publication choices
   off by default and avoid putting a reusable request in a navigation URL.
4. Sign the exact route body for `POST /api/v1/account/route`. Show the
   returned Lightning address and require a fresh settings read after a
   conflict or an ambiguous save. For the existing pilot, retain its assigned
   alias. Use signed CAS setup to update existing settings. The updated
   fixed-alias policy verifies that the signer still owns the configured Free
   address before inserting a new route version.

## Wallet inbox

Use the signed CAS list action to display pending and issued payments. Use the
signed export action for a user-selected claim. Import returned proofs in
memory through the same wallet path as manual token import. Verify the mint
and lock, persist the pending swap before submitting it, and update the wallet
history only after committing the resulting proofs. Link the local activity
entry to the opaque CAS operation without using it as a replacement for
proof-level replay checks.

The wallet may complete a recoverable operation after reconnect while unlocked.
Routine automatic receipt may use the established wallet-owned relay transport
when its identities, trust and replay handling have been verified. Never
trigger repeated Nostr signer prompts as part of a background poll. Retain
signed manual export in the CAS inbox for recovery and compatible wallets.

## Browser authorization

Set `CAS_WALLET_API_ORIGIN` to a single HTTPS wallet origin for the integrated
API. Its default is unset. This permission is separate from the landing page's
navigation setting.
Permit cross-origin POST only for enrollment challenge, preview and route,
settings challenge and read, and inbox challenge, list and export. The browser
sends only JSON and the NIP-98 Authorization header. Use omitted cookie
credentials, no-store, no-referrer and redirect rejection. Keep private
responses out of caches and vary cross-origin responses on Origin.

The same wallet origin can read the two public LNURL-pay paths already
forwarded to the claimant. This permission is GET-only and requires no
authorization header or cookies. It does not change admission, amount limits or
legacy Lightning Address handling at the ingress. Use an explicit list of
supported HTTPS discovery and callback origins for outgoing wallet lookup.

Keep the challenge's existing server-side checks. Before invoking the signer,
the wallet verifies that the challenge URL has the configured CAS origin, the
exact action path, and the expected one-use query. The signature covers the
exact POST body, method and URL. Check the returned signer's key against the
active wallet identity. Request a fresh challenge after expiration, rejection
or a previous use. Never forward signed authorization to a different origin.

The browser permission does not grant registration or record access. Existing
CAS enrollment, admission, ownership and recovery checks still apply.
Keep the wallet CSP limited to the reviewed CAS and mint origins and whatever
approved relays the wallet actually uses. CAS pages need no wallet API access.

## Acceptance on the joined candidate

- Two distinct loopback HTTPS origins with a disposable database, approved
  mint fixture and disposable signer. Verify signer rejection, an account
  switch during confirmation, a route-create conflict, a paid receipt
  followed by reload and a replay that adds zero after claiming.
- Verify isolation with a second signer and a different browser origin, and
  verify unrelated CAS routes do not participate in the browser permission.
  Ensure no plaintext proofs, keys, or signed events enter navigation URLs,
  browser storage outside the vault, HTTP access logs, or test output.
- Preserve standalone signed inbox export. Verify receive, restore and
  subsequent claim from a clean browser profile before a one-address live
  acceptance window.
