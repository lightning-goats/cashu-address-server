# Disconnected wallet tests

These tests use synthetic identities, an in-memory IndexedDB implementation,
disposable encrypted wallets and a temporary patched Nutshell SQLite mint.
The wallet modules run in Node. The Cashu SDK makes its usual JSON requests
through a test-only fetch function, an anonymous process pipe and the issuer's
ASGI router. No port, service, user wallet or provider account is needed.

## Direct transfers

Use a clean offline test directory with Node supporting Web Crypto and Web
Locks, the wallet lockfile dependencies, and the additional test dependency
pinned here. With cached packages, run `npm ci --offline --ignore-scripts
--no-audit --no-fund` in both the wallet root and this directory. Set
`PATCHED` and `PYTHON` as in the
[issuer fixture](https://github.com/lightning-goats/lightning-goats/blob/e32b5d875d10a4cee696f06a6f98ccdfb7795e22/deploy/breez-reserve/tests/zero-fee.md).
Set `ISSUER_TESTS` to that revision's `deploy/breez-reserve/tests` directory.
From here run

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/selection.mjs "$PYTHON"
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node direct.mjs "$PYTHON"
```

The experimental route chooser uses the wallet's actual fee preview.
An address alone can select Direct only with a compatible locked request
and zero sender and recipient fees. The supported request here has one
relay hint compatible with the existing transport. No relay is substituted.
The test holds missing or uncertain results. A separate, definitive absence
signal and approval bound to recipient, amount and maximum debit permit
only external quote review. They are explicit fixture inputs. An invoice
or a zap cannot switch to Direct, even when the address also qualifies.
All choices remain outside the product bundle.

The two accounts exchange 1, 21 and 100 sats both ways. Each leg exercises
an address lookup, exact review, missing swap reply, vault reopen and mint
restore. A relay double refuses delivery before storage, stores without
acknowledging and then accepts a retry of the identical encrypted event.
The original recipient comes back online and recovers a lost redemption
reply. Duplicate events and a stale encrypted backup must add no credit.
The assertions cover the actual wallet writer, balances, Activity, mint
liability and simulated reserve call counts. Never log the pipe or payloads.

A relay double cannot establish WebSocket delivery, browser storage or
background availability. These tests do not exercise the CAS deployment,
a public Lightning invoice, or a release artifact. They cannot authorize
an internal melt or a change to fees.

## Private MCP and ordinary Send

See the [operator and agent instructions](../../agent/README.md). This
separate mode uses the shipped wallet modules. It requires explicit zero
rates for sender and recipient, with no Lightning fallback. It makes no
change to the default pilot build or public MCP. Use the patched source in
[the issuer recipe](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests/zero-fee.md)
at that commit, including the accounting fix. Do not mix the older protocol
harness dependency directory with these issuer tests.

From a clean checkout at the exact branch commit, use a disposable workspace,
cached npm packages and Node 24 with Web Crypto. Install the matching
Playwright Chromium headless shell before disconnecting, or pass an isolated
`CAS_CHROMIUM` executable. Prepare `PYTHON` as the absolute path to the test
virtualenv interpreter without resolving its final symlink. Use a non-root
namespace with only loopback enabled, a private temporary home, PostgreSQL
16 or 18, GNU tar, git, OpenSSL and a new `OUT` directory name. No other
interfaces, service credentials, user profile, environment files or real
backups should be available. `CAS_BIN` is the verified, schema-31-capable
guest recovery executable under [#104](https://github.com/lightning-goats/cashu-address-server/pull/104).
Use `PG_BIN` for the PostgreSQL bin directory.

```sh
export PYTHONPATH="$PATCHED:$ISSUER_TESTS"
for dir in wallet wallet/agent wallet/tests/offline; do
  npm --prefix "$dir" ci --offline --ignore-scripts --no-audit --no-fund
done
npm --prefix wallet test
npm --prefix wallet/agent test
node wallet/tests/offline/direct.mjs "$PYTHON"
bash wallet/tests/offline/mcp.sh "$PYTHON"
bash wallet/agent/candidate.sh "$OUT"
(cd "$OUT" && sha256sum --check --strict *.sha256)
name="cas-internal-wallet-$(git rev-parse HEAD | cut -c1-12)"
tar -C "$OUT" -xzf "$OUT/$name.tar.gz"
export CAS_MCP_BUNDLE="$OUT/$name"
(cd "$CAS_MCP_BUNDLE" && sha256sum --check --strict SHA256SUMS)
npm --prefix "$CAS_MCP_BUNDLE/wallet/agent" ci --offline --ignore-scripts --no-audit --no-fund
npm --prefix wallet/agent test
bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

To exercise an independent reader, set `CAS_MCP_PYTHON` to an interpreter
with `mcp==1.26.0` and `httpx==0.28.1` before the final command. Set
`CAS_MCP_PYTHONPATH` only if these libraries require a separate import
directory. Without this option the TypeScript SDK still tests the complete
return. Compare archive hashes from two independent clean builds and with
the pinned handoff before extraction. A checksum alone gives no signing
authority. Never trust a manifest supplied by an untrusted archive.

The protocol test uses the official TypeScript SDK, TLS and WSS over
loopback, the encrypted vault on a temporary IndexedDB implementation
and a disconnected mint. It simulates delivery loss and forces
same-operation recovery.

The SDK starts without a token. Its first POST receives a 401 challenge.
The TypeScript and optional independent Python readers use their own
[OAuth clients](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization)
to discover protected-resource and authorization metadata. A separate
test-only HTTPS issuer simulates pre-registration and user consent. Both
clients must present the exact resource, callback, state and S256 proof
for an authorization code. The issuer accepts no reusable client secret.
Only the read scope is requested initially, even if the resource advertises
return capabilities. The reader verifies the credited receipt before a
separate TypeScript authorization requests the two additional scopes.
That consent alone leaves the wallet allowance at zero. An independent
approval inside the encrypted wallet is still required. No token or
pairing file is printed. Keep the real authorization server independent
of this disposable test double.

The browser run uses separate desktop and mobile-sized Chromium profiles,
the packaged web
service over a local socket, actual database grants, signed route enrollment,
opt-in, revoked consent, automatic claims, local pairing and the private
resource from the staged bundle. The local proxy substitutes the expected
Host only on the isolated SDK leg. Chromium maps the fixed WSS test name
to loopback. The test allows local network access in those disposable
profiles only. Wallet, CAS and mint HTTPS fetches are intercepted. Service
workers are blocked. HTTP ingress, the signer, OAuth provider, reserve and
receipt relay are fixtures. This does not attest a live client, mobile device,
current production code, background operation, CAS inbox delivery or physical
recovery. Keep the browser logs aggregate-only.

Expected results are two reviewed address bindings, two explicit consents,
no profile writes and no invoices. An incompatible runtime, foreign pairing
file and withdrawn consent fail before spending. Balances go 1/0 → 0/1 → 1/0,
with two unique encrypted gifts and four swaps. Both profiles retain one
debit and one credit on reopen. Expect no reservations, zero fees, unchanged
backing and zero additional reserve calls. Check external pricing and the
invoice guard separately with the issuer and protocol controls below.

### Two NWC grants during a private MCP return

Run the same [private MCP check](#private-mcp-and-ordinary-send) with
two additional NWC connections. Use Goats
[#223](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c)
and the [patched test mint](#a-new-sat-alongside-older-proofs) for this
run. Use a new unprivileged loopback namespace, a fresh private home,
Node 24 and a preloaded npm cache. Neither a browser nor PostgreSQL is
required here. From the repository root use

```sh
set -eu
export PYTHONPATH="$PATCHED:$ISSUER_TESTS:$ISSUER_TESTS/../collector"
for dir in wallet wallet/agent wallet/tests/offline wallet/tests/offline/protocol; do
  npm --prefix "$dir" ci --offline --ignore-scripts --no-audit --no-fund
done
bash wallet/tests/offline/mcp.sh "$PYTHON" --shared
bash wallet/tests/offline/mcp.sh "$PYTHON" --send-first
```

The [two grants](protocol/mcp-reservation.mjs) use separate clients,
keys and subscriptions with the same wire implementation. Each has a
1,000 msat ceiling. Each advertises `get_balance`, `list_transactions`
and `pay_invoice`. An independent fixture generates two distinct signed
unroutable test invoices and stops before the clients start. Neither is
an invoice for the Direct transfer. The wallet remains internal-only.

| Point in the same encrypted guest vault | MCP available / reserved, sats | Available to each NWC connection, msat |
| --- | --- | --- |
| Before ordinary Send | 0 / 0 | 0 |
| After verified spendable receipt | 1 / 0 | 1,000 |
| Both Direct actions queued for the same revision | 1 / 0 | 1,000 |
| After issuer commitment with the return reply held | 0 / 1 | 0 |
| Reopened before recovering the original output | 0 / 1 | 0 |
| After recovery, collection and MCP revocation | 0 / 0 | 0 |

An MCP SDK client exercises HTTP over TLS and the WSS link. A second
unlock of the same encrypted vault serves both signed NWC requests.
Hold the writer, queue both real Direct callers and wait until both
exclusive requests appear in the Web Locks queue. While the sat is
still available, both NWC payments must report `RESTRICTED`. The
reference service refuses new invoice payments on an internal-only
wallet. It retains reconciliation of existing payments.

Release the lock. In `--shared` the SDK request enters first and the
competing ordinary Send fails. In `--send-first` ordinary Send enters
first and the SDK review goes stale. Require zero remaining allowance
in either case. After the winner's committed swap loses its reply,
reopen the issuer and both sessions. Only the winning operation can
recover the original output. If Send won, the SDK must keep refusing
its stale review. This control cannot count as an agent return.

Repeat both original signed invoice requests during the reservation
and on reopening. Submit fresh signed request IDs for the same terms
at each checkpoint as well. Require `RESTRICTED` in every case.
Each check preserves the original reservation, revision and operation.
No invoice history appears on either connection. Check that revoking
one grant leaves the other reader working. Reopen and verify both
revocations. Separately, restore an old encrypted backup in a new test
database. Require zero agent authority, unavailable app grants during
reconciliation, no remaining server keys afterward and zero added value.

Expected totals per run are one debit and credit per wallet, 1/0 → 0/1 → 1/0,
two gifts, four swaps, one restore, zero fees and unchanged reserve calls.
Only Direct sends can commit in this mode. The
[separate writer test](protocol/writer.mjs) races four invoice payments
on an external-enabled test wallet with a simulated reserve.
The NWC service, relay, IndexedDB environment and OAuth issuer here are
test fixtures. This check cannot establish real client availability,
external settlement or an attended run.

### Run both MCP clients through the packaged listener

For [#100](https://github.com/lightning-goats/cashu-address-server/issues/100),
also run the following in a loopback-only network, unprivileged, once per
PostgreSQL major. Use nginx with TLS and WebSocket support and the two
verified extracted packages. Keep the wallet built at
[`cb7d1b6`](https://github.com/lightning-goats/cashu-address-server/commit/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2)
and the native CAS at [`f3e5917`](https://github.com/lightning-goats/cashu-address-server/commit/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a).
Verify the [pinned archive digest](https://github.com/lightning-goats/cashu-address-server/pull/103#issuecomment-8291730162)
before extraction. The driver also checks the wallet inventory. Use this
checkout for the test code only. For the issuer use the pinned Nutshell
with [Goats #223](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c)
and its matching tests. Install the staged service dependencies offline
as above. The independent Python 3.11+ test interpreter needs
`mcp==1.26.0`, `httpx==0.28.1` and `oauthlib==3.3.1` for the explicit return.

```sh
export CAS_MCP_PYTHON="$TEST_SDK_VENV/bin/python"
export CAS_MCP_BUNDLE="$EXTRACTED_CB7D1B6"
export CAS_CHROMIUM="$ISOLATED_CHROMIUM"
CAS_TEST_MCP_EDGE=yes bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
CAS_TEST_MCP_EDGE=python bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

Each command starts a fresh test cluster and profiles. The staged
`serve.mjs` runs as a separate process behind a temporary nginx listener.
The SDKs preserve the resource name and send the original Host through
HTTPS to loopback. The browser uses the staged WSS route. Test certificates
are ephemeral. Only the test harness selects the local port. Both
protected-resource metadata routes must advertise the same exact resource,
issuer and permitted scopes at each stage.

1. Start in read-only mode. Both SDKs begin without credentials, discover
   the 401 challenge and use PKCE S256. Verify the incoming spendable sat
   and the private receipt. Lock the wallet. Require `unavailable` on lock
   and after unlock until a fresh pairing.
2. Disconnect, restart the listener for a separately approved test return
   and pair with a new owner-only file. Check that the original reader
   retains five tools. The chosen SDK requests separate OAuth consent.
   Require zero allowance and refused preparation before local approval.
3. The first command executes via the TypeScript SDK. The second keeps
   TypeScript read-only and executes via the Python SDK with an explicit
   OAuthlib authorization code exchange. In the Python case, repeat the
   same preparation, compare the complete terms and use `payment_status`
   to check only the allowed fields. Reject other addresses and excess
   amounts. After independent receipt confirmation require the same result
   on repeat execution. Refuse a fresh request and execution after revocation.
4. Restart in read-only mode and reconnect locally. Verify five tools,
   original status, zero allowance, denied preparation and execution, and
   no read access after disconnection. Reopen both wallets and the issuer.
   Require balances 1/0 → 0/1 → 1/0 with four swaps and two gifts, one
   debit and one credit per profile, no fees, reservation or external payment.

The registered clients, OAuth consent, relay, signer, wallet HTTP delivery,
CAS and mint request routing and funding remain test fixtures. No real
client account, live endpoint, production gateway acceptance, identity
provisioning or spending permission follows from the result. Do not use
the private files, trust roots or nginx fixture in a deployment.

### A new sat alongside older proofs

For [#99](https://github.com/lightning-goats/cashu-address-server/issues/99)
repeat the [packaged listener test](#run-both-mcp-clients-through-the-packaged-listener)
with the same versions and dependency pins. Use **only** the temporary
issuer and reserve. The driver checks SHA-256 of the loaded #223 issuer
writer, ledger, adapter and funding fixture. A path pointing at the older
writer must fail before funding. Run both SDK variants on PostgreSQL 16 and 18, one
fresh process at a time. Do not use the delivery or coupled recovery flags.

```sh
CAS_TEST_PRINCIPAL=yes CAS_TEST_MCP_EDGE=yes \
  bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
CAS_TEST_PRINCIPAL=yes CAS_TEST_MCP_EDGE=python \
  bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

The [issuer fixture](mint.py) starts at **100 input ppk**. Fund 21 sats as
1, 4 and 16. Seed only the first disposable vault with those three original
proofs. Leave the second empty. The first wallet should show 21 other sats
and zero available. Attempt ordinary Send to the second address and require
refusal with no swap. This mode leaves the mint's keyset responses intact.

Before measuring the two payments, the fixture activates a fresh zero-rate
test keyset and reopens the issuer. Confirm the original rate and original
unspent proofs after the change. The new default would affect every user
of that keyset. No production setting or rate change is implied.

Use a separate 1 sat simulated inbound settlement for the first wallet's
actual test spending key. Require the project invoice guard and one NUT-20
issuance. Restore the same blinded output and compare it with the original.
The [browser driver](../../agent/test-principal.mjs) presents that locked
token to the wrong profile first. Refuse it with no balance change. Import
in the original profile for 1 sat, then present the same token again for
zero. This one zero-fee import swap precedes the measured window.

| Point | First / second available | Excluded original value | Backed / outstanding |
| --- | --- | --- | --- |
| Before new issuance | 0 / 0 | 21 | 21 / 21 |
| After import | 1 / 0 | 21 | 22 / 22 |
| After Send | 0 / 1 | 21 | 22 / 22 |
| After the one-use MCP return, revocation and reopen | 1 / 0 | 21 | 22 / 22 |

After Send require a second 1 sat review from the first wallet to fail,
even though the old inventory contains a 1 sat proof. Require every input
and output of the four Direct swaps to use the new keyset for exactly
1 sat. Require no reserve calls during the measured window. Check
the three old proof states independently on the issuer, both keyset
balances and fee totals after reopen. Count the separate funding import
only in the first profile. Both profiles must retain exactly two Direct
entries with matching references.

This checks funding separation for the test wallet. It provides no
conversion, sponsor, credit facility or live source of the new sat.
Actual historical fee reconciliation and a separately approved, fully
backed source of zero-rate principal remain required.

### Separate offline delivery run

Use a fresh fixture for the ordinary Send fault tests. The executable
wallet and private service from [the staged candidate](https://github.com/lightning-goats/cashu-address-server/commit/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2)
can also be tested unchanged. Verify that package against the
[pinned inventory](https://github.com/lightning-goats/cashu-address-server/pull/103#issuecomment-8291730162)
before setting `CAS_MCP_BUNDLE`. The same test works with the
[Goats #223](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c)
patches on the pinned Nutshell source. Use the corresponding tests and
collector files from that same commit.

```sh
CAS_TEST_DELIVERY=yes bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

The sender starts with 122 backed test sats. For each of 1, 21 and 100
sats run ordinary Send and the reverse transfer with the recipient locked.
Drop the result of the committed sender swap. Reopen the wallet and ledger,
check the pending send and retry delivery. Require identical encrypted
publication bytes. Reconnect the recipient, replay the relay history twice,
lose its committed swap result and reopen both wallet and issuer. Check
matching receipt references, exact debit and credit, zero fee and no pending
reservation on both sides after each leg. Expect six unique gifts, 12 swaps,
12 restores of the original outputs, unchanged backing, zero invoice rows,
zero profile changes and no external dispatch. This mode never pairs an MCP
client. The separate agent return remains capped at one sat.

After the measured round trip the browser harness runs a separate equal-value
control. It adds another 1 sat credit, finds the **older** receipt from the
original sender's private reference, expires a new review, checks that both
interfaces withdraw the allowance, then manually returns the extra sat.
Expect four additional swaps in that control only. No payment references,
proofs or wallet identifiers belong in evidence logs.

### Recover both backups against the same issuer

Use the [paired rehearsal driver](https://github.com/lightning-goats/cashu-address-server/pull/106)
with `--coupled` in a loopback-only test environment. Build the wallet from
the earlier pinned archive revision above. Use this checkout solely as
the test driver. The harness supplies the mint over an inherited socket
and requires both SDKs. No application setting selects the control socket.

This run uses **one existing test sat** from the recovered guest receipt.
Its browser profiles use two fresh synthetic enrollments and a separate
temporary CAS database. Keep the OAuth and relay fixtures running. Lose
the mint reply after commitment of the authorized return. Close the two
profiles, stop the browser CAS web process, verify a base backup plus WAL,
stop its source database and start the same web binary against a verified
copy. Compare the exact owners, addresses, encrypted routes and opt-ins.
Recover the issuer and load six fresh profiles from encrypted downloads.

| Pair of backups | Required result |
| --- | --- |
| Before each respective spend | Remove one spent input from each. No inherited connection or unused allowance. |
| Return reserved | Authenticate both addresses. Restore the one original output, review pending state and manually replay the identical gift twice. Count one collection. A fresh connection may inspect the original status with zero allowance. |
| After collection and disconnection | Reopen the advanced issuer. Check restored proofs, 1/0 spendable, no reservations, one debit and one credit per wallet with matching receipt references. |

Expect exactly four swaps, one output restore and two unique gifts. No
additional issuance, fees, outgoing reserve payments or automatic retries.
This is a financial and browser recovery test with disposable local signers.
It does not establish recoverability of live owners or real reserve history.

## NIP-47 and external pricing control

The protocol harness is an isolated experiment, outside the app build.
Use the same patched source and interpreter. The protocol tests also
need the client dependencies pinned in `protocol/package.json`. Use an
isolated test dependency tree, or point `NODE_PATH` at matching, already
available client packages. No client package is a product requirement.

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/writer.mjs "$PYTHON"
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/interop.mjs "$PYTHON"
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/lifecycle.mjs "$PYTHON"
```

See the [protocol matrix](../../../docs/wallet-acceptance.md) for the
specification and the separate attended release gate.

- The app SDK reads a disposable in-memory QR. A second client implements
  its own connection, signing, NIP-44 v2 encryption, discovery, subscriptions
  and correlation. Both use signed WebSocket frames over paired streams.
  The service advertises only allowed methods. History is extension 05.
  Notifications are absent. Bare or legacy encryption requests receive
  a v2-only error with unknown result type. The negative control sends
  both real legacy ciphertext and v2 messages with unsupported tags.
  A legacy-only client cannot decrypt this response. Without a supported
  envelope the provider cannot know the method for the required result
  type. Keep this interoperability question open. The service never
  decrypts NIP-04 or executes the requested payment.
- The reference wallet accepts fixed, whole-sat BOLT11 invoices. The
  disconnected test adapter produces the required wire prefix with
  throwaway keys, no Lightning node and no route. External invoice and
  LNURL services are simulated. The issuer, wallet, NUT-20 claim, NUT-11
  lock, proof checks, quote, change and fee calculations are real test code.
  Amountless or sub-sat requests are refused. The fixture supports 900
  second creation terms. A pre-existing invoice always uses invoice payment.
- Send, two grants and a mock local agent contend for the existing wallet
  writer. There is one proof inventory and one pending operation. The
  encrypted test session associates the app with the pending quote and
  the existing Activity update. Only its principal may recover the result.
  Reservations exclude whole selected proofs. Budgets check the maximum
  including input fees and the quoted routing reserve. History reports
  the actual paid fees after verified change.
- The positive-fee control exercises the old proof schedule with a 3 sat
  fee reserve, 1 sat final routing charge and 1 sat input fee. The
  zero-input-fee control still charges 1 sat on its simulated external
  route. Neither case pays an internal public invoice. The latter path
  stays disabled without an authoritative, recoverable exclusion decision.

The lifecycle test drops the service connection, locks the session and
checks that no app can start work after foreground loss. It restores a
pre-revocation snapshot and a separate pending operation into empty stores.
The test adapter retires every restored connection as part of reconciliation.
The owner can finish the original quote. A fresh pairing cannot inherit
the old proof. A production wallet would also need durable protection
against running old profiles concurrently on separate devices.

The node identity, block information and proof for an issued incoming
invoice come from the disposable test fabric. A wrong proof must stop
credit even after issue. The test verifies the matching hash before
committing the incoming receipt and again when restoring a pending claim.
A real wallet needs a reviewed, authenticated source of that evidence.
These test-only calls are unavailable to the public client.

All inputs are ephemeral. The simulated reserve and CAS substitute survive
issuer and wallet reopen in memory. The tests do not cover their own power
loss. Lifecycle gating uses a foreground flag. Browser suspension, actual
pairing UI, background availability, deployed TLS, notification extensions, durable
server-side receipts, independent host verification and a signed release
are outside this test. The agent fixture has no MCP listener or credentials.

## Test relay with TLS

Run each wire scenario again in its own process with Node and OpenSSL 3
on a disconnected Unix test machine.

```sh
for scenario in interop one-mint lifecycle zap shared; do
  PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/secure-relay.mjs "$PYTHON" "$scenario" || exit 1
done
```

The default tests exchange WebSocket frames over paired streams. This
variant adds TLS 1.3, server identity verification and an HTTP upgrade
for every relay connection. It rejects the wrong certificate name before
any upgrade. An ephemeral certificate is trusted only by the test clients
and never written to disk. The streams stay in memory. No DNS lookup,
TCP listener, external relay, proxy or system trust change is involved.
Test connection counts only cover the local relay.

## Simulated same-mint invoice outcome

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/one-mint.mjs "$PYTHON"
```

Keep this test separate from Direct and from external pricing. Each ordinary
invoice first has to fail the issuer's existing internal melt guard. A
**fictional** inbound provider then excludes external settlement. Only this
test transport answers the melt request. It requires an exact set of inputs
and uses the recipient's original blinded, locked issuance plan. The sender
receives a matching preimage only after the test issuer reports spent inputs
and recoverable outputs. The external issuance quote must stay unpaid.

Run both directions for 1, 21 and 100 sats. One sender loses each first
successful response, reopens and reconciles the same quote. The other
uses the independent SDK and spends the received value back. Both wallets
check lookup, history, zero fees, grant separation and duplicate suppression.
The recipient is disconnected during each payment. The issuer's backing
stays constant. The test requires zero external value dispatches.

The helper retains invoice orchestration in memory across wallet and
ledger reopens. Use the issuer fixture's separate process-exit tests for
recovery between stores. Neither experiment demonstrates real provider
exclusion. Do not enable internal payment of public invoices from these
results.

## One wallet across payment types

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/secure-relay.mjs "$PYTHON" shared
```

Two wallets keep the same vaults for three cycles. Send selects Direct
before any invoice. The relay refuses a gift, stores it on retry but loses
the acknowledgment, then acknowledges the same bytes. The recipient
reconnects, collects once and spends the credit back under the simulated
invoice assumptions above. The 1 and 100 sat payments use NWC. A scoped
agent fixture handles 21 sats. Both wallets check the same Activity and
available balance after each operation.

The agent uses a fresh disposable signature over a one-use challenge
and request commitment. The test covers the wrong signer, stale session,
replay, expiry, a changed maximum, foreground loss, restricted methods,
isolation from the app and revocation. Its cumulative budget bounds the
entire fee-inclusive debit. This is an in-process authentication test.
It implements no MCP endpoint or unattended execution. It leaves public
read-only tools unchanged.

## Separate NIP-57 control

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node protocol/zap.mjs "$PYTHON"
```

The profile-only test uses two isolated mint ledgers, a local LNURL
discovery/callback double, a disposable receipt signer and a simulated
external payment link. The first, ordinary invoice must produce no zap.
The second invoice commits to the signed kind 9734 bytes. A confirmed
inflow fixes the kind 9735 time even while the recipient is offline.
Redelivery and a rebuilt receipt retain one event ID. Recipient proof
collection then adds one sat exactly once. Both sides reopen their mint
ledgers with the test fabric retained in memory. A payment-hash set is
only a model of downstream attribution. No CyberHerd service, reward,
physical feeder or public Nostr relay participates.

## Recovery is three separate checks

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node recovery.mjs "$PYTHON"
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node seed.mjs "$PYTHON"
```

Use a Node version with built-in SQLite. The invitation experiment uses
the [schema 28 view](../../../migrations/0028_automatic_inbox.sql) in
SQLite with only the view creation syntax adjusted. It first reproduces
the failure of using that automatic criterion for guest manual access.
The proposed **manual-only** test witness binds the original operation,
domain, owner, alias, route version, recipient lock, journal projection and
admission time. It signs before the test invoice and includes a commitment
to the original blinded plan. Each list or export also needs a fresh
synthetic owner signature and one-time challenge. Recovery never supplies an
automatic timestamp. Conflicting authenticated accounts stay blocked.
The issuer restores the original outputs and tests reject pending
(injected), spent and duplicate credit. The test covers ordinary and zap
receipts after route rotation.

The test witness, journal projection, historical assignment, NIP-98 check
and store are substitutes. No production witness, migration, grants or
PostgreSQL handlers are implemented here. Existing history lacking that
evidence stays ineligible. Keep invitations closed pending independent
recovery with an actual authenticated source and both deployment roles.

The seed test uses the wallet dependency tree's BIP39 implementation and
Cashu SDK. A new worker gets 12 disposable words and the test origin, scans
a bounded 96 positions per keyset including a gap, checks DLEQ and discards
spent proofs. A restored coin from a retired test keyset must spend at full
value. A stale encrypted wallet can recover its other unspent proofs. Only
the backup including the pending operation can reconstruct its random
handoff. A separately encrypted recipient key is needed to redeem it. This
does not migrate a legacy vault, restore arbitrary imported keys from words,
guarantee an unlimited search or add a seed UI to the reference wallet.
