# Browser enrollment and owner recovery

Visit `/cas/setup` to paste or scan a wallet's amountless **Receive Locked
Ecash** request. The preview shows a fingerprint of the compressed spending
key before the user approves the exact route form. On return visits the
signed settings action reads the current version before a replacement.
A new route applies only to future invoices.

Browser signing uses the installed NIP-07 signer. On Android the fallback
opens a NIP-55 signer and accepts the signed event from the clipboard. Keep
the same tab open until approval. Only the signed event returns to the page.
The page holds payment data in memory and sends exact signed action bodies.
[NIP-07](https://github.com/nostr-protocol/nips/blob/master/07.md)
[NIP-55](https://github.com/nostr-protocol/nips/blob/master/55.md)

The payment page at `/@name` is opt-in. Direct Cashu disclosure is a separate
selection. Both QRs render locally. An opt-in NIP-05 lookup maps the name to
the owner's lowercase public key. On an existing site set
`CAS_LEGACY_NIP05_FILE` to the reviewed legacy registry. Legacy values keep
priority, and every lookup preserves the configured legacy entries.
[NIP-05](https://github.com/nostr-protocol/nips/blob/master/05.md)

Open `/cas/inbox` to sign, list payments, retry the original transport or export
an unspent token. The QR is generated from the token in the browser. Clear it
after import. Import with the corresponding wallet spending key. Copying a
payment address or wallet request cannot grant spending authority.

At the edge set `CAS_ENROLLMENT_ENABLED=yes` for enrollment and
`CAS_PUBLIC_PAGES_ENABLED=yes` for opt-in pages and the combined directory.
Provide `CAS_ORIGIN`, the database connection and the established route key
for enrollment. Route the private inbox separately and set
`CAS_INBOX_UPSTREAM` before enabling the inbox links under live ingress.
The browser bundle uses a same-origin content security policy and local QR
dependencies. It uses no third-party scripts or remotely fetched images.

The browser fixture used Playwright 1.61.1 and headless Chromium at a
390-pixel viewport, through disposable HTTPS Nginx and PostgreSQL 16.
It exercised fresh signed settings, image-file QR decoding, route approval,
payment QRs, public opt-out, preservation of the legacy NIP-05 entry, and
signed inbox access. An HTML-looking display name rendered only as text.
The NIP-55 clipboard route still needs an Android signer test. Profile import
currently validates a pasted signed kind 0 event. Live relay discovery,
signed metadata updates, physical camera interaction and stock-wallet sending
are separate acceptance work.

To repeat the fixture, use the Nostr bundle from the pinned Goats checkout and
a local Playwright installation with its Chromium build.

```sh
CAS_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright \
CAS_NOSTR_BUNDLE=/path/to/lightning-goats/web/vendor/nostr.bundle.js \
tools/browser/test.sh /usr/lib/postgresql/16/bin
```
