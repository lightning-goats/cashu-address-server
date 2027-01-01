# Wallet setup, payments and recovery

## Receive locked ecash

1. In Cashu Wallet for Android v1.0.2, add the mint URL shown by your CAS operator. Set up the wallet's Nostr identity and receiving relays. Under **Settings → Privacy**, turn on **Use WebSockets**, **Listen for payment requests** and **Claim received ecash automatically**.
2. Open **Settings → Locked Ecash → Your key → Show QR**. Share the QR labeled **Receive Locked Ecash**. If the screen shows **Your Key**, complete Nostr setup and reopen the QR. A raw public key provides the lock only. An ordinary Cashu request has no spending lock. CAS needs the reusable, amountless request with both the lock and receiving transport. [Pinned Android settings source](https://github.com/cashubtc/wallet/tree/46ae1d3b5565de29c23b3e030601566d12a37039/android/app/src/main/java/com/cashu/me/ui/settings)
3. Open `/cas/setup` on the deployment origin. Paste the request or scan its QR, preview the route and check its spending-key fingerprint before signing. Use a Nostr extension, or use the Android signer option and return the signed event to the same browser tab. The social signer authorizes enrollment. The wallet's original spending key redeems proofs.
4. Choose whether to show a public page at `/@name` and whether to disclose a direct Cashu request there. Review the address and QR before sharing. To add the address to your Nostr profile, review and sign the update, then publish through CAS if your operator enabled it or export the signed event for your Nostr client. The free address and private inbox are available without a paid plan. Member and higher plans add optional alias and account features. [Profile update guide](browser.md#profile-lookup-and-signed-update) [Membership](membership.md)

| Method | Sender action | Recipient evidence |
| --- | --- | --- |
| Lightning | Paste the Lightning address or scan its Lightning QR in a compatible wallet. Review the amount and pay the invoice. | Check the private inbox for settlement and issuance, then the wallet for receipt and net sats. |
| Nostr zap | Use a client that sends NIP-57 zaps to the CAS address. Review the target and amount before paying. | Verify the zap receipt in the client and check the locked ecash in the wallet. |
| Direct Cashu | In a compatible Cashu wallet, scan or paste the direct request from the public page. Review the mint and send from that mint. | The wallets handle delivery and redemption directly. Look for it in the receiving wallet. CAS inbox, reports and webhooks have no record of that transfer. |
| NIP-61 nutzap | Use a NIP-61 client for a recipient whose signed kind 10019 lists the mint and receiving key. The client sends a public kind 9321 event with locked ecash. | Use a compatible client that holds the matching nutzap spending key. The NDK fixture records which wallet and mint versions redeemed successfully. [Protocol test evidence](protocol-tests.md#nip-61-client-run-with-a-disposable-relay-and-mint) |

Mint input fees and proof denominations can reduce net sats. A relay acknowledgment records acceptance by the relay. A proof marked spent records consumption by the mint. The wallet history shows what arrived on the device.

## Share nutzap receiving details

Use a NIP-61 wallet under the same Nostr identity as your enrolled account. In that client, review its mint, relay and receiving-key preferences and export its signed kind 10019 event. In `/cas/setup`, open **Nutzap receiving details**, sign to view sharing settings, paste the signed event and sign to share it. The capability appears while your payment page is public. To withdraw consent on CAS, sign to hide the receiving details. Use your NIP-61 wallet to update or remove the independent preferences it published to relays.

CAS validates both signatures and shows the recipient identity, separate receiving key, sat mints, relays and source event ID. It keeps the latest accepted event position to reject stale updates. It imports the current wallet event without changing its preferences. CAS does not fetch relay URLs or host a nutzap listener. Verify the current signed kind 10019 in your sending client before paying. The stock Cashu Wallet automatic private receipt described above uses NUT-18 and NIP-17.

## Recover a payment or change wallets

Keep your seed backed up using your wallet's recovery procedure. Imported spending keys require their own backup. To recover an uncollected payment you need the original spending key and the original proofs. Open `/cas/inbox` with the Nostr identity that owned the payment when it was created. Retry delivery, authorize a new receiving inbox where enabled, or export proofs the mint reports unspent. Import the private text or QR in the recovered wallet and clear it from the browser. If the mint is unavailable, retry export when it returns. Direct wallet-to-wallet receipts depend on the wallets and transport for recovery. [Private inbox](inbox.md)

To save the exported proofs for later, download an encrypted file and keep its recovery code separately. The recovery page and the offline opener both recover the original token for import into the wallet with the restored spending key. [Portable encrypted backup](inbox.md#portable-encrypted-backup)

Use signed settings to replace the route and confirm the new fingerprint. Future invoices use the new route. Hold on to the old wallet key while payments to it can still arrive. Preserve both the Nostr account and wallet backups for recovery.

## Stock Android acceptance

Run after the operator supplies the staging origin, mint URL, test identities and authorized payment cap. Use two disposable wallet seeds and their own Nostr routes. Record the CAS revision, app version, OS, mint, time window and gross and net sats for each case. Share aggregates and pass or fail results with deployment coordination. Keep invoices, private keys, raw proofs, tokens and signed payloads out of the issue.

For a disposable stock-app run, provision a mint HTTPS hostname and a WSS relay reachable by the test wallet. Use a certificate chain trusted by the released APK for the mint. Cashu Wallet v1.0.2 uses CDK 0.18.3, whose default Bitreq transport loads bundled WebPKI roots. Keep the mint claimant API and recovery journal on their own private interfaces. Share only the staging URL and approved amount with the device operator. Use the established private provisioning channel for credentials and TLS keys. [Pinned CDK transport configuration](https://github.com/cashubtc/cdk/blob/v0.18.3/crates/cdk-http-client/Cargo.toml)

The hosted `stock-locked-qr` workflow verifies the released APK, creates an offline emulator wallet, and reads its actual **Receive Locked Ecash** QR. It checks the CAS preview and completes signed enrollment with a separate fixture Nostr identity and disposable PostgreSQL. It verifies the stored route and rejects a checked-in ordinary request. After the emulator shuts down, native CAS and pinned disposable Nutshell use the same request for two independent 15-sat payments. The fixture checks both proof sets against the spending key and observes both signed gifts for the Nostr transport from the QR. Relay acceptance in that run comes from a fixture. The device receipt and balance checks below need a trusted disposable mint.

1. Set up wallets A and B with the steps above. Check that the signed enrollment works with the Android signer and that an ordinary request is rejected. Reuse A's locked request for the rest of the run.
2. Put A's phone in airplane mode. From an independent payer send two distinct Lightning invoices of the same authorized amount to A, plus one signed zap. Pay B separately. Confirm A's three payments settle and issue while its phone is offline. [Observe and verify the zap receipt](#verify-the-zap-receipt) from the configured receipt relay.
3. Reconnect A, open the wallet, and compare its three receipts and net balance change with CAS. Check that B receives its own payment only. In the disposable relay, repeat delivery of an original signed gift to A, confirm the relay actually sent that event to A's subscription, and verify the wallet balance and receipt count stay the same. Test the inbox retry separately. It checks the mint and suppresses proofs that are already spent.
4. From a compatible sender wallet pay A's public direct request with funds already at the mint. Record the sender's input and fee and A's actual receipt. Check that CAS creates no invoice or inbox entry for it.
5. For recovery, leave a separate payment's receiving wallet offline. Export from its CAS inbox, restore the corresponding key into a clean wallet and redeem the export. Reopen the original wallet and verify the same payment adds no value a second time. Record relay eviction and an aged fresh wrap as a separate run when the staging relay can reproduce them.

### Verify the zap receipt

Collect the actual payer inputs before settlement. In a private local
`expected-zap.json`, set `recipient` to the enrolled recipient's Nostr
hex key, `signer` to `nostrPubkey` from the staged LNURL discovery
response, `amount_msat` to the authorized amount, `invoice` to the exact
BOLT11 returned through the callback, and `request` to the exact signed
kind-9734 JSON submitted in the callback's decoded `nostr` parameter. Store
`request` as a JSON string and preserve its whitespace.

```sh
cargo build --locked --example staging_zap
target/debug/examples/staging_zap observe "$STAGING_RECEIPT_RELAY" < expected-zap.json
```

Run against an approved receipt relay. The verifier subscribes for up to 60
seconds and checks the receipt and request signatures, signer, copied target
tags, payer tag, exact invoice, amount, and invoice commitment to the original
request bytes. If the receipt includes a preimage, the verifier checks it
against the payment hash. CAS receipts may omit the preimage. Record settlement
from the CAS inbox and record wallet redemption separately.

To verify a receipt already captured by the payer's relay client, put the
expectations under an `expected` field and the signed event under a `receipt`
field, then pass the combined JSON through stdin to `staging_zap verify`.
Record only the verifier's result and keep the inputs private.

### Start the disposable CAS stack for the attended test

Use the [pinned protocol harness](protocol-tests.md) and its prepared Nutshell
virtual environment. On the disposable test host, have the host owner
prepare an empty setgid directory, mode `2750`, owned by the unprivileged
fixture operator and grouped to the staging Nginx workers. Its enclosing
directories must allow Nginx to traverse to that directory. Keep its path
short enough for Unix sockets. Run the stack with the approved external
staging origins and leave this terminal open.

```sh
tools/protocol-harness/run.sh --attended-cas \
  /path/to/pinned-goats /path/to/pinned-nutshell /usr/lib/postgresql/16/bin \
  --origin "$STAGING_CAS" --mint "$STAGING_MINT" --relay "$STAGING_RELAY" \
  --edge-parent "$STAGING_EDGE_PARENT" --wallet-port 9490
```

The fixture prints `cas_edge_socket` and `wallet_upstream` when the edge
and private dependencies are ready. Point the isolated CAS vhost's
`cas_edge_origin` upstream at the printed Unix socket. Point the mint
vhost at the printed loopback HTTP upstream. Start the separate staging
relay with the wallet's request as described below. For zaps, add
`--receipt-relay "$STAGING_RECEIPT_RELAY"` using an approved separate WSS
relay that accepts public receipt events. The signer and LNURL zap
advertisement are enabled together.

This command starts fresh PostgreSQL, the CAS web, claimant, inbox and
delivery processes, the recovery journal and the disposable mint. The CAS
processes use the packaged database roles and run as the fixture operator
with separate disposable credential directories. The private sockets,
logs and credentials stay in the operator's temporary directory. The
command discards the stack's state on exit. The
[native staging procedure](native-staging.md) covers host users, service
units, permissions and durable state.

To connect a separately provisioned disposable claimant, start only the
mint fixture with an optional loopback port for the wallet-facing routes.

```sh
tools/protocol-harness/run.sh --attended /path/to/pinned-goats /path/to/pinned-nutshell 9490
```

The startup record gives a loopback wallet upstream, the two private CAS
origins, the fixture invoice-signing public key, and the directory containing
the separate mint and journal client credentials. Copy those named provider
credentials through the existing private provisioning channel for the
disposable claimant. Use the approved HTTPS staging mint hostname for
`CAS_MINT_URL` and in the stock wallet. Configure its existing staging TLS
ingress to proxy to the reported wallet upstream. The disposable CA
authenticates the local private interfaces. The stock app connects to the
staging hostname under its trusted public certificate chain. Limit that
staging ingress to the approved CAS and device test sources.

The wallet upstream supports key discovery, proof-state lookup, restore and
swap. Keep the private quotation and recovery interfaces on the fixture
host. Once the payer has requested the fixture invoices and the receiver is
offline, enter `settle COUNT` in the terminal with the total pending invoice
count, including any zap invoice. For example, enter `settle 2` for two
ordinary payments. Wait for `settled_fixture_invoices` to match that
count and confirm issuance in CAS before reconnecting the receiver.
Use the synthetic invoices only in the test environment. Enter `quit`
after collecting the evidence to close the listeners and discard the
disposable mint and recovery data.

### Render the disposable mint and relay ingress

Once the host owner supplies approved DNS names, TLS certificates, and test
source addresses, render the two vhosts for review in the existing Nginx
`http` context. The defaults route the mint to loopback port 9490 and the
relay to loopback port 9482. Use `--listen-ip` for each approved IPv4 or IPv6
listener. The renderer expects `fullchain.pem` and `privkey.pem` below each
hostname directory in the existing certificate root.

```sh
python3 deploy/ingress/render-wallet-staging.py "$MINT_HOST" "$RELAY_HOST" \
  --listen-ip "$STAGING_BIND_IP" --allow "$CAS_SOURCE" --allow "$DEVICE_SOURCE" \
  > wallet-staging-vhosts.conf
```

The mint vhost forwards key discovery, checkstate, restore and swap. The
relay vhost accepts WebSocket upgrades on `/`. Both enforce the configured
source addresses and matching TLS and HTTP hostnames. Stage the reviewed
configuration with the host owner and run `nginx -t` before any authorized
reload. Keep the private mint, journal and CAS operations origins outside
these vhosts.

### Record stock Android balance and receipt evidence

Use the pinned APK, an empty disposable wallet, the staging mint, and the
staging relay. Select an English home screen with the sat balance and completed
ecash rows visible. Use one to three payments so all their rows fit on Home.
The observer reads Android accessibility output on the device selected by its
ADB serial. It prints timestamps and amounts without retaining the screen
contents, wallet keys, tokens, or relay identifiers.

```sh
python3 tools/wallet-fixtures/stock_ui.py baseline --serial "$ADB_SERIAL"
# Reconnect the wallet after settlement and issuance, leave Home visible,
# and pass each payment's expected net after the verified mint fees.
python3 tools/wallet-fixtures/stock_ui.py receipt --serial "$ADB_SERIAL" --net 14 14
# After the staging relay accepts the repeated delivery, watch Home for 30 seconds.
python3 tools/wallet-fixtures/stock_ui.py replay --serial "$ADB_SERIAL" --net 14 14
```

The net amounts above are examples for two 15-sat payments with a 1-sat
redemption fee each. Use the amounts from the actual fixture. Use a fresh
disposable wallet for each run and keep unrelated payments off it. A second
relay acknowledgment alone can be a duplicate ACK without another event sent
to the device. Record the disposable relay's repeated send to the subscription
before treating the replay window as evidence.

### Independently verify consumption at the disposable mint

While the wallet is still offline, take the authenticated CAS inbox export for
each issued payment. Keep the export responses in private files. Do not paste
the tokens into a wallet or use them for a separate redemption. The example
below expects two inbox export JSON responses. The index keeps the public
lookup points and face values in payment order and discards token and proof
secrets. Keep the index private too because the lookup points correlate with
individual mint payments.

```sh
umask 077
cargo build --locked --example staging_receipt
jq -s . export-a.json export-b.json |
  target/debug/examples/staging_receipt index "$STAGING_MINT" > receipt-index.json
target/debug/examples/staging_receipt unspent "$STAGING_MINT" < receipt-index.json
# After the stock app shows both completed credits
target/debug/examples/staging_receipt spent "$STAGING_MINT" < receipt-index.json
# After the repeated relay send and the wallet replay observation
target/debug/examples/staging_receipt spent "$STAGING_MINT" < receipt-index.json
```

Compare each face value against its authorized invoice and require the same
index SHA-256 for every observation. Share the aggregate observations, wallet
balance and completed rows, and redacted relay timing. Keep the exports, lookup
points, exact event IDs, and routing identifiers out of the issue. The mint
observations prove consumption of the original proofs. The stock APK displays
which balance it credited. Both are needed alongside the relay evidence and the
CAS record of the same payment and issuance totals before and after replay.

### Replay an original gift on the disposable relay

For stock-device staging, the relay fixture binds to loopback and retains only
signed gift wraps with NIP-44 v2 framing addressed to the supplied disposable
transport public keys.
It keeps up to 32 gifts in memory and has no mint or spending credentials. There
is no production installation. The host owner can put it behind an approved
disposable WSS hostname on the existing TLS ingress. Use an isolated staging
vhost with WebSocket upgrade forwarding and restrict ingress to the CAS and
device test sources. Set that WSS URL as the only approved relay for this
test in both the wallet and staged CAS configuration. Generate each disposable
wallet's locked request with that relay configured and save the requests in
private files. The fixture derives the transport keys from the requests and
checks their relay scope. Keep the mint and claimant interfaces on their
respective origins.

```sh
cargo run --locked --example staging_relay -- \
  9482 "$STAGING_MINT" "$STAGING_RELAY" alice-request.txt bob-request.txt
```

Leave its terminal open for the test. Record each `gift_stored` slot while the
device is offline. The wallet's later subscription should produce
`gift_sent` records with source `history`. Once the device has credited the
payments and NUT-07 reports the proofs spent, enter `replay SLOT` in the relay
terminal. A `gift_sent` record with source `replay` confirms that the relay sent
the same signed event to a matching subscription. Use the local connection
number to distinguish the test subscriptions. Check the wallet's balance and
completed rows during the replay window to verify it added no credit. Enter
`quit` to stop the fixture and discard its stored gifts. Keep any ingress
records that contain test IP addresses private.

## Wallet Connect acceptance

Use the [versioned NIP-47 matrix](wallet-acceptance.md) for the integrated wallet. No particular client is required.

Pair two independent clients using QR and same-device handoff. Test the foreground, locked, hidden, disconnected and closed states. Reconcile any unknown outcome before retry. Never expose the connection URI.

### Historical Android example (optional)

On Android open **Settings → Nostr → Wallet Connect** in Cashu Wallet, enable it and set a payment limit. Transfer the private connection QR or code directly to Primal's external wallet setup. In Primal Web this is under **Settings → Connected Wallets**. Keep the connection credentials in the wallet and client, and clear the clipboard after pairing. Use **Reset connection** in Cashu Wallet to replace the code and revoke the old pairing. [Primal external wallet instructions](https://nostr.com/nprofile1qqs9xtvrphl7p8qnua0gk9zusft33lqjkqqr7cwkr6g8wusu0lle8jcpr4mhxue69uhkummnw3ezucnfw33k76twv4ezuum0vd5kzmp0v9s4jy)

Use a disposable funded wallet and the authorized cap. Pay two distinct invoices or zaps and verify each reported preimage hashes to its own invoice payment hash with an independent wallet or verifier. Attempt a payment above the configured limit, cancel another at the client confirmation screen, and confirm neither settles. Repeat a bounded payment while Cashu Wallet is backgrounded, then again with the phone disconnected, and record whether and when each finishes. Reset the connection and confirm the old pairing can no longer pay. Reconcile any ambiguous attempt before retrying it. These are optional historical device checks. Offline receipt of locked ecash and NWC spending have different requirements.
