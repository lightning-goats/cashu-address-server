# Creator preview

Creator adds campaign aliases, signed aggregate reports and read-only OBS goals.
Its prepaid term runs independently of Member. An upgrade leaves the original
Member term intact and a Creator renewal extends only the Creator term.
Historical campaign names remain assigned to their owner. New campaign
payments stop after Creator grace. Free and independently eligible Member
addresses continue to accept payment.

Opt in under Membership to enable aggregate reporting. Optional renewal notices
appear on the signed membership page within seven days of a term ending and
during grace. They use the service's current time and do not send messages
through Nostr or another external channel.

## Reporting

Create an alias under Creator campaigns, then sign to view or download the
last 1 to 31 UTC calendar days. The CSV and the dashboard contain the same daily
counts and sats. Received sats count authenticated CAS Lightning settlements.
Issued sats count the recipient-locked proof face value recorded by CAS. Neither
field establishes wallet receipt or redemption. The figures exclude unpaid
invoices and wallet-to-wallet Cashu outside the service. Reports contain no
payer, quote, invoice, token or raw zap fields.

## OBS goal

Choose a campaign and create a goal link. Add the private URL to an OBS Browser
Source. Anyone with the URL can read the campaign's aggregate progress until
the link expires. It cannot create aliases, read payments or change the goal.
Share the rendered overlay and keep its browser-source URL private.

The goal counts authenticated campaign settlements starting on the link's
creation day in UTC. It shows the total received and target in sats. The link
holds a randomly generated token in the fragment. The browser strips the
fragment after opening the page and uses the token in the Authorization header.
The database stores the digest. Creator can revoke each link or disable reports
to revoke all links. The public endpoint does not accept tokens in query
parameters. Expired or suspended accounts lose overlay access.

## Staging and remaining capabilities

Migration 0013 keeps existing Member terms and orders. The Creator feature and
its admission switch both default to off. Preview against disposable state with
the provider contract in membership.md. For the Creator SKU the checkout
request adds plan set to creator. Its BOLT11 description hash commits to
“Cashu Address Creator {operation}”. Member keeps its previous wire format.

Keep Creator admission disabled for public rollout until authenticated webhook
delivery, operational privacy review, and the real merchant integration are
verified. This preview does not enable Organization or physical automation.
