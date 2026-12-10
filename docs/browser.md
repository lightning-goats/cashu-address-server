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
The NIP-55 clipboard route still needs an Android signer test. Physical camera interaction and stock-wallet sending require device acceptance.

### Profile lookup and signed update

With a browser signer, **Find my signed Nostr profile** requests the signer's public profile through the optional relay reader. A pasted signed kind 0 event also works. CAS suggests the editable profile text and shows the picture URL as text. Loading suggestions leaves payment routing under the existing signed enrollment flow.

After loading or saving your CAS address, open **Add this address to my Nostr profile**. Review the change. To change a prior `lud16`, explicitly choose replacement. CAS checks that the source event author owns the active address and prepares an update preserving other metadata and tags. Sign the proposed event, then choose **Publish signed update** on deployments that enable it. You can also export and publish the signed JSON using a Nostr client with signed event import.

The optional `cas-profile-relay` unit has a separate Unix socket and no database access or credentials. Set `CAS_PROFILE_RELAYS` to one through four operator-approved WSS relays on port 443 and add `CAS_PROFILE_RELAY_UPSTREAM` to the edge environment after staging verification. The reader accepts only matching signed kind 0 and kind 10002 events it receives before end of stored events. It returns the newest verified result among responding relays and returns NIP-65 write hints only when already in the allowlist. Connects use the existing pinned-public-address and verified TLS path. Lookup completeness depends on the configured relays. [NIP-01](https://github.com/nostr-protocol/nips/blob/master/01.md) [NIP-65](https://github.com/nostr-protocol/nips/blob/master/65.md)

`CAS_PROFILE_PUBLISH_ENABLED` defaults to `no`. When enabled, the edge rechecks active address ownership and the relay worker independently verifies the approved event. Publication requires a complete preflight from every configured relay and stops on a newer profile. With NIP-65 metadata, only advertised write relays inside the allowlist can receive the event. Without a signed relay list, the configured relays serve as the write destinations. A partial attempt can be retried with the same signed event for five minutes. Relays already serving that event count as confirmed. Relay acknowledgment applies to the signed event ID. Simultaneous edits outside the configured relays, or edits made after preflight, can still race with publication because Nostr provides no conditional replacement. Public relay and attended phone verification are pending.

To repeat the fixture, use the Nostr bundle from the pinned Goats checkout and
a local Playwright installation with its Chromium build.

```sh
CAS_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright \
CAS_NOSTR_BUNDLE=/path/to/lightning-goats/web/vendor/nostr.bundle.js \
tools/browser/test.sh /usr/lib/postgresql/16/bin
```

## Browser appearance

The native web service serves a generic Cashu Address theme by default.
Set `CAS_SITE_BRAND=lightning-goats` to use the Lightning Goats palette and
the bundled project mark. The mark comes from the Lightning Goats site's
`overlay/images/lightninggoatslogo1.png`. Other operators can keep the generic
presentation.

Set `CAS_BROWSER_WALLET_ORIGIN` to an HTTPS origin, with no credentials, path,
query, or fragment, to show a link to that wallet. The web service exposes the
two display settings as same-origin JSON at `/cas/assets/appearance.json`.
The option adds navigation only and carries no signer identity, wallet
request or token. CAS pages continue to use same-origin API connections.

For a dedicated landing host, set `CAS_BROWSER_LANDING_ORIGIN` to its HTTPS
origin. Serve the landing document and its same-origin assets there. Send
setup and inbox navigation to `CAS_ORIGIN`, where those actions sign their
existing origin-bound challenges. Configure edge redirects for landing-host
setup and inbox links when JavaScript is unavailable. Scope the landing
virtual host to the landing document and assets.
