# Private claimant and recovery interface v1

The native `claimant` command accepts LNURL requests on
`CAS_CLAIMANT_ENDPOINT`. The edge forwards the two LNURL paths over a Unix
socket selected by `CAS_CLAIMANT_UPSTREAM`. Leave the upstream unset to keep
both payment paths disabled. Enrollment has its own setting. The socket
bindings require restricted directories and set mode 0660. The web process
does not need the private mint or journal credentials.

The claimant uses independent pinned CA, client identity, and bearer
credentials for the configured mint and recovery HTTPS origins. It rejects
redirects and uses fixed scoped paths, bounded responses and timeouts.
The fixture demonstrated that the expected claimant identity and credential
succeeded while a wrong CA, ordinary edge identity, and wrong token failed.

## Mint endpoint contract

The HOME mint owner must approve and implement these proposed routes. An
ordinary public or feeder route cannot fulfill them.

| Method and path | Semantics |
| --- | --- |
| `GET /private/cas/v1/keysets/active` | Return `id`, `unit` set to `sat`, `input_fee_ppk`, and `keys` from denomination to compressed public key. |
| `GET /private/cas/v1/keysets/{id}` | Return the requested original keyset, including inactive keys needed for verification. |
| `PUT /private/cas/v1/quotes/{operation}` | Create a quote idempotently or return the original invoice for exact terms. Conflicting terms return 409. |
| `GET /private/cas/v1/quotes/{operation}` | Return `operation`, `quote`, `payment_hash`, boolean `settled` and `settled_at` from authenticated mint state. The timestamp is the original Unix time in seconds for a settled quote and null otherwise. |
| `GET /private/cas/v1/quotes/{operation}/recovery` | Under a separate read-only identity, return the original quote reply nested under `quote`, the same `settled_at`, and boolean `issued`. Preserve the original invoice and commitment after expiry. Return authoritative quote, settlement, and issuance state from one consistent mint read. |
| `POST /private/cas/v1/quotes/{operation}/restore` | Accept the array of original blinded outputs and return `outputs` and `signatures`. Empty arrays indicate no recovered promises. Preserve original order. |
| `PUT /private/cas/v1/quotes/{operation}/issuance` | Require the exact ordered outputs frozen by quote creation and a valid NUT-20 `signature`. For an identical retry return the original promises. |

Send quote fields in this order as a compact UTF-8 JSON object for the
commitment. The fields are `operation`, `amount_sat`, `unit`,
`description_hash`, `claim_pubkey`, `keyset_id`, and `outputs`. Each output
contains `amount`, `id` and `B_` in that order. Hash ASCII
`cas-mint-quote-v1` followed by the compact JSON with SHA-256. The reply
returns `operation`, `quote` set to `cas-{operation}`, `request`,
`payment_hash`, `claim_pubkey`, and the hex `commitment`. Operation IDs
use canonical lowercase UUIDs. Keys and hashes use lowercase hex.

The recovery identity can use only the recovery lookup. Missing quotes and
outages leave the encrypted record on hold, with no fallback to quote creation.
If the lookup says `issued`, CAS requires the original promises from restore
even if the normal issuance endpoint would accept a retry. The immutable
settlement timestamp makes rebuilt zap receipts retain their original event ID.

The mint must enforce the original outputs on every endpoint that can issue
CAS quotes. The authenticated client alone cannot enforce HOME's write policy.
When a restore response contains some but not all promises, the claimant holds
the operation for retry. A complete response is verified before storing one
encrypted proof set and enqueueing private delivery.

## Recovery journal endpoint

`PUT /private/cas/v1/recovery/{operation}` writes the entire encrypted record
to independent durable storage. Return `operation` and `digest` only after
the durable write. Operations are immutable and exact retries return the same
acknowledgment. Reject conflicting records. SHA-256 covers ASCII
`cas-personal-payment-record-v1`, raw 16-byte operation UUID, four-byte
big-endian key identifier byte length, the identifier bytes, 12-byte nonce,
and raw ciphertext, concatenated in that order. JSON encodes byte arrays as
integer arrays. The claimant has append authority. Off-host restore orchestration
and replay require separate credentials and procedures.

The native `journal` command implements this receiver. Point
`CAS_RECOVERY_DIRECTORY` to a pre-created directory accessible only to the
journal service account, and bind `CAS_JOURNAL_ENDPOINT` in a restricted
directory. Install a private TLS frontend for this socket on the independent
recovery host. Require a verified journal client identity there and forward only
the scoped PUT path. Give the journal process its own `journal-token` credential.
The receiver writes a mode 0600 temporary file, syncs it, publishes it using an
exclusive hard link, and syncs the containing directory before acknowledging.
An exact retry rechecks the persisted bytes and syncs the directory. Filesystem
link and sync behavior, independent storage, capacity, backup, and restore still
need verification on the intended host.

## Configuration

The journal and mint credential names are `journal-ca`, `journal-client`,
`journal-token`, `mint-ca`, `mint-client`, and `mint-token`. The claimant
also reads `route-key` and `payment-key`. Use separate TLS identities and
bearers, separate PostgreSQL and process permissions, and credential directories.
Configure `CAS_MINT_PRIVATE_ORIGIN`, `CAS_JOURNAL_ORIGIN`,
`CAS_INVOICE_KEY`, `CAS_NETWORK`, `CAS_INVOICE_MAX_AGE_SECS`,
`CAS_MIN_MSAT`, `CAS_MAX_MSAT`, the established enrollment and
database settings, and `CAS_PAYMENT_KEY_ID`.

The native command leaves zaps disabled unless the operator configures
`CAS_RECEIPT_PUBLIC_KEY` and `CAS_RECEIPT_RELAYS`. The separate
[publication workers](publication.md) must be ready before advertising receipt
support. Public mint and journal integration, stock wallet acceptance and
ingress deployment are pending.
