# Free and Member

Free keeps the generated address, wallet binding, opt-in payment page and
private inbox. Member adds a named alias and additional aliases up to the
configured limit. Existing profile settings control public visibility, direct
Cashu disclosure and the matching NIP-05 lookup. Your Nostr identity, original
address and access to previously received payments remain available after
Member expires.

Open /cas/member and sign with the same Nostr account as your Free address.
The page shows the current fixed sat price and term before checkout. Choose
Lightning or the independent Cashu merchant checkout. Optionally reserve a
name during payment. Sign to check the order after payment or to load recent
orders. Member is prepaid, with no recurring wallet debit.

Renewal adds a full term to the later of the active term end and reconciliation
time. Aliases continue accepting new payments during the configured grace
interval. After grace, new payments to Member aliases are unavailable. The
aliases remain assigned to their historical owner and reactivate when Member
is renewed. Outstanding personal invoices still settle to their original
wallet bindings. A temporary name hold expires with the order. If a payment
settles late after someone else takes the name, the prepaid term still applies
and the owner can choose an available alias. The generated npub1 namespace is
reserved for Free addresses.

## Merchant contract

Use a distinct merchant certificate and token on a private origin with verified
mTLS. The origin represents membership revenue at the existing mint and
Lightning integration. Use a merchant receiving key for Cashu. Scope the
credential to PUT and GET /private/cas-merchant/v1/orders/{operation} for
this service's own operation namespace.

- PUT takes operation, rail, amount_sat and expires_unix and returns operation,
  rail, amount_sat, checkout_ref and payload. Exact retries return the identical
  checkout. Conflicting terms fail. The Lightning payload is a BOLT11 with the
  description hash of the UTF-8 string “Cashu Address membership {operation}”.
  Its checkout reference is the payment hash. The invoice signer, network,
  amount and expiry must match the pinned order. The Cashu payload is the exact
  HTTPS URL at the configured checkout origin and /checkout/{operation}. Its
  checkout reference is an opaque lowercase 32-byte hex value bound to the
  single-use order.
- GET returns the same operation, rail, amount and checkout reference, with
  final_payment null until the merchant verifies receipt. After verified
  Lightning settlement, return kind lightning_settled, payment_hash and
  paid_unix. The hash must be the original payment hash. For Cashu, return
  kind cashu_redeemed, redemption_id and paid_unix only after final redemption
  at the configured mint. The redemption ID is globally unique within the
  Cashu rail and formatted as lowercase 32-byte hex. Reuse the result for
  repeated reads after settlement, including late settlement.
- The adapter verifies exact net merchant receipt and prevents reuse of the
  same economic payment under another order. CAS compares the authenticated
  reply to the frozen order and also enforces unique settlement references in
  PostgreSQL. A wrong rail, amount or checkout reference leaves the order
  pending. Personal payments use their own claimant and accounting.

The catalog uses fixed sats. Fiat pricing and exchange-rate quotes are outside
this catalog. Before activation, verify terms, public availability and merchant
settlement end to end for both rails. The disposable PostgreSQL suite runs the
signed checkout with `cas_member` and checks that this role cannot read personal
invoices or issued proofs. Synthetic merchant responses exercise Lightning
settlement, Cashu redemption, duplicate rejection and renewal. Provision and
verify the actual adapter before activation.

## Stage and pause

Apply migration 0012 and its grants, then stage the optional native membership
service. Use the sample environment values as fixture prices. Install its
merchant credentials and set the web role's membership socket when enabling
the feature. The default configuration hides the commerce API and browser
entry. Once orders exist, set CAS_MEMBER_ADMISSION_ENABLED=no to pause new
purchases while continuing to reconcile and show existing orders. Keep
membership orders, receipts and identities in protected backups. The merchant
retains its independent source of payment truth.
