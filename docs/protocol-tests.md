# Protocol test evidence

## HOME disposable compatibility run

| Check | Result |
| --- | --- |
| Stock Android builder on JVM | Kotlin 2.5.0 compiles the tracked builder and Bech32 encoder from Cashu Wallet v1.0.5 at `5d221c01e41bb07e4e919416d809d85f9f85fd7f`. The Rust parser accepts the emitted locked request and rejects the ordinary request. |
| Independent request format | Nutshell 0.22.1 at `3ab0137b0c6b214cecc2f883be606a668ae74e60` independently encodes the Android artifact as NUT-26. The parser returns the same route for both encodings. |
| Issuance | Nutshell with patches and fixtures from Lightning Goats `31fc04ef0462062fedd65c3d5b9c7cf8d01999f6` serves three distinct 15-sat invoices for two recipients. The Rust library prepares the blinded outputs and signs the ordered claim with NUT-20. It verifies the mint invoice signature, configured signer, mainnet currency, exact amount, description digest and expiry. The mint rejects issuance before payment. After the response is discarded, NUT-09 returns the original promises. The Rust library rejects partial or reordered signatures and altered DLEQ evidence before releasing verified proofs. |
| Delivery and redeem | Node v26.15.1 uses the pinned Goats NIP-17 wrapper and Nostr bundle locally. Only the intended transport key decrypts each gift. The wrong spending key fails. Each right key redeems 14 sats at a fixture fee of 100 sat per thousand inputs. The Rust NUT-07 lookup IDs return ordered unspent states before redemption and spent states after redemption. Trying to spend the same proofs with fresh outputs fails. The reserve fixture observes zero outgoing payment attempts. |
| Direct same-mint Cashu | CAS adds its mint restriction to the Android builder artifact. Nutshell independently decodes the published request and checks the unchanged request ID, lock and Nostr transport. A sender spends 14 sats of existing proofs in a same-mint swap to make 13 sats of locked outputs. The recipient decrypts the local gift, verifies the DLEQ proofs and redeems 12 sats. A wrong key and a duplicate redemption fail. The reserve fixture observes zero additional invoice creations and outgoing payments during this step. |
| Offline wallet and relay eviction | A valid wrap is created on a simulated clock eight days before the wallet returns. The wallet's seven-day filter excludes the aged event, then the relay fixture evicts it. The pinned Goats transport wraps the original locked proofs again. An identical retry shares the same event ID and a second fresh wrap has a distinct ID. Both fresh wraps decrypt to the same original proofs and request ID. The disposable mint accepts one 14-sat redemption from the 15-sat proof set and rejects redemption from the duplicate envelope. |
| Portable encrypted backup | The Web Crypto module encrypts the first issued proof set as a Cashu token. The independent offline Node opener writes the identical token to a private file. Recovered proofs redeem 14 sats with the original key. The mint rejects the wrong key and a duplicate spend. Chromium opens a fixture file with networking disabled, and the recovery tests reject altered files and mismatched codes. |

The mint and reserve use disposable credentials and directories. The LN backend
simulates settlement. No relay is contacted and neither Android device behavior
nor iOS behavior has been tested on a device. The harness exercises the existing
project endpoint only inside the disposable reference mint. CAS requires its own
reviewed contract before staging.

The [stock-device checklist](wallet.md#stock-android-acceptance) covers live-wallet receipt, relay catch-up and repeat payments. The historical Android check is optional.

Use the [versioned NIP-47 matrix](wallet-acceptance.md) for the integrated wallet. No particular client is required.

## Native CAS payments against disposable Nutshell

The application fixture uses the pinned Nutshell and Lightning Goats revisions
above, native CAS HTTP routers and workers, a disposable PostgreSQL cluster,
and Nginx with the shipped CAS route include on loopback. The web, claimant,
inbox, delivery and signer connect using their own packaged PostgreSQL roles.
The fixture checks that web cannot read encrypted wallet routes, the claimant
cannot read publication inputs, the inbox cannot read raw invoices, delivery
cannot read encrypted payment capsules, and the signer cannot read delivery
observations. Two independent Nostr
owners sign enrollment requests. Both generated addresses resolve through
Nginx. One ordinary 2-sat invoice goes to a paid alias during membership
grace, and a 50-sat invoice goes to the other owner's free address. They
exercise the fixture's advertised minimum and maximum. The callback
rejects values below and above that range, a fractional-sat amount, and
an integer that would overflow its millisatoshi parser. The first owner
also receives two distinct 15-sat signed zaps. Two copies of one signed event and a second
event are submitted concurrently. Copies return the same signed BOLT11.
The two distinct events return independently committed invoices, settle
separately and produce one verified receipt each. All four payments stay
unissued until settlement.

The native private HTTP client uses fixture mTLS and separate mint and journal
bearers. The fixture bridge requires a durable CAS journal file before creating
a quote and translates the private CAS API into requests to the pinned mint.
The bridge drops the journal acknowledgment for one zap after the
recovery receiver has persisted its encrypted record. The first callback
reports temporary unavailability and leaves the operation without an
invoice. Concurrent exact retries reuse the same journal operation, bytes
and acknowledgment. The bridge requires the recovered acknowledgment before
accepting the mint quote request.
For the second zap, the bridge drops the reply after Nutshell has created
the BOLT11 and recorded the original receive with the reserve. CAS retains
the journal-confirmed operation without a locally recorded invoice. An
exact zap retry goes back to the pinned mint endpoint using the same
operation. The mint returns the identical BOLT11 and creates no additional
reserve receive.
The copied mint fixture recognizes the CAS quote prefix so Nutshell can verify
the original CAS NUT-20 signature. The funding fixture supplies settlement.
The bridge checks the submitted outputs against the frozen quote. It is only
a test adapter. HOME still needs to provision and verify the production
contract, including mint-side enforcement on every claim path.

The Rust workers publish into a local event sink. The sink stores the first
private gift and withholds its acknowledgment. The publisher retries the
exact signed envelope and records the second acknowledgment in PostgreSQL.
The receiver deduplicates by the unchanged event ID. Each gift opens only
with the intended transport key and retains its reusable request ID. Python
independently checks each receipt's Nostr event ID and Schnorr signature,
BOLT11 commitment, and settlement. In single swaps the mint pays 1 sat
from the 2-sat invoice and 14 sats from each 15-sat zap after the input
fee. It rejects the other wallet's key and fresh attempts to spend the
same proofs. The synthetic
reserve balance stays constant and the fixture receives zero outgoing
payment attempts.

With the mint healthy, the test creates the operator's admission pause
file while four invoices are outstanding. A fresh callback refuses to
create an invoice, and an exact zap retry returns its stored BOLT11.
The test removes the file for the automatic outage test, then pauses
admissions again before reconnecting the mint. The file stays in place
through settlement, issuance, publication, and the owner inbox recovery.

The fixture closes the claimant's private mint connections without responding
while the reserve records settlement for all four admitted invoices. The
first invoice has a signed 10-second expiry. The reserve records payment
after that expiry, and the test compares the recovered payment's stored
settlement time with the expiry of the original BOLT11. A new
invoice callback returns the temporary-unavailability error. After three
failed attempts, the breaker refuses a fourth without contacting the mint.
An exact signed zap retry still returns its stored invoice. The public
payment page and signed inbox list still work, and there is no issuance
before CAS observes settlement. Once the adapter responds again, the claimant
reconciles all four invoices through its regular polling schedule. During
the outage, one recipient signs a route replacement with a new spending key,
transport key, and request ID. All three of their outstanding payments still
arrive at their original transport and request ID. The replacement wallet
cannot decrypt those deliveries, and Nutshell rejects its spending key for
all three proof sets before the original key redeems them. The
fixture moves the first owner's paid alias past grace before settlement.
After reconnecting, the expired alias refuses new invoices while the
owner's free address still resolves. The alias invoice settles with the
same stored owner, alias, and original route version. The fixture also
suspends the other recipient in PostgreSQL before settlement.
After reconnecting, the callback refuses new invoices for that account and
its signed inbox reports the original payment as paid and issued. A fresh
owner signature can export the same proofs as the gift, while the other
account's signed export receives HTTP 404. The owner redeems the 32-sat
proof from the 50-sat invoice, exports only the remaining 18 sats after
a real Nutshell NUT-07 query. The owner and a new receiving identity sign
a recovery request that preserves the original spending key. The new
inbox cannot open the original gift. Its fresh gift contains exactly the
same 18 unspent sats, under the original request ID and lock, and the
original spending key redeems that remainder. Two swaps
return 31 and 17 sats after
fees. After both spends, export returns HTTP 409 with no proofs to recover.

Between settlement and issuance, the copied disposable mint switches
its active keyset using Nutshell's mnemonic rotation. Nutshell can still
return the previous public keys and rejects signing new outputs under
that inactive keyset. CAS retains all four pending issuances under the
original keyset. The disposable fixture reactivates the old keyset,
after which the workers retry and issue the identical blinded outputs.
Redemption uses the original recipient keys. The test-only reactivation
route is installed into the copied mint launcher.

After the original keyset is active again, the bridge closes one connection
after Nutshell has accepted issuance. CAS still reports that operation as
pending. On the next attempt the bridge forwards a partial NUT-09 reply,
and CAS holds the operation without storing proofs or queueing delivery.
A later retry returns the complete promises. The bridge checks them
against the discarded reply and asserts that the claimant never resubmits
an accepted issuance.

The fixture lets one worker obtain an issuance lease and simulates its
expiry in PostgreSQL before the worker sends a claim. Two claimants on
separate PostgreSQL pools then process the queue concurrently. The expired
lease cannot reschedule the reclaimed operation. Every original payment
has one successful mint issuance and one delivery.

The fixture restores a logical account, address, and wallet-route snapshot
from before admission into a separate database. It imports a surviving
encrypted journal record twice using a dedicated recovery identity and
the original Nutshell quote and settlement. The restored claimant recovers
the original promises through NUT-09. The new private gift decrypts to
the original proofs and the recreated zap receipt keeps its original
event ID. The original and recovered publications use isolated test sinks.
The receipt publishers connect as `cas_signer` in both databases using the
deployment grants. The test checks that the role cannot read delivery
observations. It still signs both original settled zaps, records relay
acknowledgments, completes the jobs and reproduces the original receipt ID
after restore.

The fixture relay evicts an acknowledged event and the database fixture
advances that payment's refresh schedule by eight days. The native delivery
worker checks the original proofs against Nutshell and publishes a fresh
signed gift for the same wallet. The fixture wallet redeems the refreshed
gift and Nutshell rejects the original gift's proofs on a second swap with
fresh outputs. The independent offline wallet test above also exercises
the seven-day subscription filter using signed timestamps.

The test then stops the CAS edge and confirms its route returns HTTP 502.
Nutshell remains available for independent redemption and duplicate-spend
checks while CAS is stopped. This models interruption of the private mint
path and the inverse CAS outage in the disposable environment.

The Android receive check compiles the pinned wallet's
`CashuRequestListener.paymentPayloadToToken` and its companion declarations
on Kotlin 2.5.0 with Kotlin serialization 1.13.0. The harness feeds it the
decrypted private-message content from the three CAS gifts and the evicted
original. The codec returns the original request ID alongside each token.
The tokens preserve the mint, unit and proofs. Nutshell independently decodes
the tokens and redeems the resulting proofs. This JVM check covers the
wallet's payload conversion. Android's
relay subscription, device storage and CDK claim path need the stock-device
run.

Use the three-argument harness command below to repeat this check. The edge is
loopback HTTP and the mint API fixture uses mTLS. Stock phones, public relays,
the live HOME mint and lg1 host isolation require separate acceptance.

The GitHub Actions job `native-mint` fetches all three pinned upstream
revisions, applies the mint patches, and runs the three-argument fixture
with the Android receive check. It uses CPython 3.11.18 and Poetry 2.5.4
with the patched lockfile.

## NIP-61 client run with a disposable relay and mint

NDK 3.0.3 signed, published and retrieved a kind 10019 preference and a kind
9321 nutzap over a local WebSocket relay. The sender used cashu-ts 4.15.0
to swap 14 sats of existing Cashu into 13 sats locked to the advertised
recipient key. The client verified the mint's DLEQ proofs. NDK Wallet 0.7.1
skipped the swap until the lock key was available, credited 12 sats and
suppressed replay. The fixture verifies a single signed, encrypted kind
7376 history entry, its reference to the original event, the net credit
and the 1-sat fee. NUT-07 returned spent for the original proofs. The
fixture recorded no new Lightning invoice or reserve payment.

The fixture preserves NDK Wallet's required NDK 2.18.1 and cashu-ts 2.9.0
dependencies. The latter rejects the fee-bearing `01` keyset, which is
tested explicitly. The adapter passes the signed event to the wallet's
NDK classes, supplies its unit to cashu-ts 4.15.0 and requires DLEQ at
redemption. Passing a v3 object directly can credit the wallet while its
asynchronous history write fails. The fixture waits for the history event
before reporting success. Public relays, stock clients and the live mint
require separate acceptance.

## Reproduce

Use fresh disposable checkouts of the pinned Lightning Goats, Nutshell and
Cashu Wallet commits above. Use CPython 3.11.18 and Poetry 2.5.4. From the
CAS repository run the following command once on the fresh Nutshell checkout.

```sh
bash tools/protocol-harness/prepare-mint.sh /path/to/lightning-goats /path/to/nutshell
```

Nutshell imports the Spark adapter at startup even though this fixture uses
GoatsReserve. PyPI no longer lists the original 0.21.1 release. The helper
verifies both patched dependency files, temporarily pins the Spark Python SDK
to 0.32.0 with its wheel hashes and installs the locked main dependencies.
It then restores the two original manifests. The protocol harness checks both
upstream patches again. This is a disposable test environment only.

Install Kotlin 2.5.0 on PATH to regenerate the fixtures.

To include the Android receive check, download the 1.13.0 JVM JARs for
`kotlinx-serialization-core-jvm` and `kotlinx-serialization-json-jvm` into
one directory. The compiler script checks their SHA-256 hashes. Compile
the codec before running the three-argument harness.

```sh
CAS_TEST_ANDROID_RECEIVE_CLASSPATH=$(bash tools/wallet-fixtures/receive-codec.sh \
  /path/to/wallet /path/to/serialization-jars /path/to/generated-codec.jar)
export CAS_TEST_ANDROID_RECEIVE_CLASSPATH
```

```sh
tools/wallet-fixtures/generate.sh /path/to/wallet /path/to/nutshell
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
node tools/recovery/test.mjs
tools/postgres/test.sh /path/to/postgresql/bin
tools/protocol-harness/run.sh /path/to/lightning-goats /path/to/nutshell
tools/protocol-harness/run.sh /path/to/lightning-goats /path/to/nutshell /path/to/postgresql/bin
```

The harness needs permission to bind temporary Unix sockets and uses Node 26.15.1 to
run the pinned wrapper. It runs with a clean environment and requires no wallets
holding funds, open ports or production credentials.

The native variant also needs Nginx and OpenSSL and binds disposable loopback
listeners. It builds the native test before entering the clean environment.

For the separate NIP-61 run, use Bun 1.5.0 on PATH. This adds a temporary loopback relay and keeps the wallet packages scoped to the fixture.

```sh
npm --prefix tools/protocol-harness/ndk ci --ignore-scripts --no-audit --no-fund
CAS_TEST_NDK_NUTZAP=yes tools/protocol-harness/run.sh /path/to/lightning-goats /path/to/nutshell
```
