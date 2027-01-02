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

## NIP-47 and external pricing control

The protocol harness is an isolated experiment, outside the app build.
Use the same patched source and interpreter. The protocol tests also
need the client dependencies in [the protocol lockfile](protocol/package-lock.json).
Use a separate offline dependency tree. No client package is a product
requirement.

```sh
npm --prefix protocol ci --offline --ignore-scripts --no-audit --no-fund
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

For the two-client test over real loopback TCP, see the
[independent relay exercise](../../../docs/planning/loopback-relay.md#two-nwc-clients).
That optional mode requires a separate pinned test executable and a
network namespace with only loopback. Keep it outside the app build.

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
