# Direct Cashu through a separate test relay

**Isolated exercise for [#99](https://github.com/lightning-goats/cashu-address-server/issues/99)
and [#100](https://github.com/lightning-goats/cashu-address-server/issues/100).**
Use only disposable profiles and value. Keep the public invoice guard and
the invitation hold. No approved participant, physical device, public
relay, live wallet, production setting or transfer is involved.

## What changes

The `--nak` option replaces the in-process delivery fixture with an
independent [nak](https://github.com/fiatjaf/nak) v0.20.7 process. It
starts with an empty in-memory event store. Chromium opens real WebSockets
over TLS 1.3. The [loopback edge](../../tools/protocol-harness/relay-edge.mjs)
forwards bytes between the browser and the test process. It does not
create, answer or replay protocol messages. The wallet code and browser
policy are unchanged. The test maps the reserved hostname
`relay.example.com` to its temporary listener in the browser only.
The ephemeral certificate is separate from the system trust store.

The [observer](../../tools/protocol-harness/observe-relay.mjs) checks
the actual frames from both browsers. Record only counts. Each event
must be kind 1059, signed, sent to the recipient's subscription and
received by the other profile. Require affirmative acknowledgments on
the originating sockets and identical bytes on repeated submissions.
Do not infer spendable value from any of these observations. Check both
wallets and the issuer independently.

## Reproduce

1. Use the [offline setup](inbox-continuity.md#reproduce), both verified
   native packages and the [packaged browser pair](inbox-continuity.md#packaged-browser-pair).
   Use a clean test checkout, a disposable home and a fresh unprivileged
   environment with only the loopback interface. Preload the exact SDK,
   interpreter, npm and browser dependencies. The browser archive and
   MCP listener remain separate unsigned inputs.
2. Supply an independently reviewed nak v0.20.7 executable and expected
   SHA-256. Keep them outside the browser archive and the signed native
   handoff. Use an absolute path to a regular file. The helper verifies
   the pin and version before starting the relay. Never supply an existing
   relay database, signer, wallet account or connection file. The relay
   uses a fresh isolated home and no inherited signing configuration.
3. Run one case at a time on each PostgreSQL major. Do not edit the
   checkout during a run. Use [the issuer and wallet pins](historical-wallets.md#reproduce)
   including the exact Goats #223 checkout, #109 wallet and #103 listener.

The driver verifies the six patched issuer files before starting the
fixture. A test directory inside an existing repository can cause
`git apply` to skip paths outside the current subdirectory without an
error. The driver limits parent repository discovery and checks the
actual patched bytes. A mismatch stops the run. The main-branch control
and Goats #223 have different expected hashes for the database writer.

```sh
export CAS_TEST_NAK="$VERIFIED_NAK"
export CAS_TEST_NAK_SHA256="$INDEPENDENT_NAK_SHA256"
export CAS_TEST_WALLET_PAIR="$VERIFIED_BROWSER_PAIR"

bash tools/protocol-harness/packaged-guest.sh --nak --inbox \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CAS_104_BIN" "$CAS_102_BIN"
```

## Relay build

HOME first tried a versioned local program. Its Go build metadata
showed a modified checkout. A version string alone cannot establish
which source was used. Use the clean [v0.20.7 source](https://github.com/fiatjaf/nak/tree/8b1c3c9403d5fdce9f8e7c77b6d6fc6f1b86302c)
and compare the binary with independent build evidence. The
[relay implementation](https://github.com/fiatjaf/nak/blob/8b1c3c9403d5fdce9f8e7c77b6d6fc6f1b86302c/serve.go)
is a test service. Only the `serve` command is used.

For a clean rehearsal build use Go 1.26.8 and GCC 15.2.0 on Linux
amd64. Building without cgo excluded the LMDB package. Start with
the pinned checkout and a populated local Go module proxy, a separate
private HOME and an empty output directory outside the checkout. Run
in a loopback-only environment. Repeat with fresh caches and a new
output directory and compare the two executables. Do not install them.

```sh
set -eu
umask 077
test "$(git rev-parse HEAD)" = 8b1c3c9403d5fdce9f8e7c77b6d6fc6f1b86302c
test -z "$(git status --porcelain)"
test ! -e "$OUT/nak"
export GOMAXPROCS=1 GOTOOLCHAIN=local CGO_ENABLED=1 GOFLAGS=-p=1
export GOPROXY="file://$ABSOLUTE_MODULE_PROXY"
export GOCACHE="$OUT/cache" GOMODCACHE="$OUT/modules" GOPATH="$OUT/path"
go build -mod=readonly -buildvcs=true -trimpath \
  -ldflags="-X main.version=v0.20.7" -o "$OUT/nak" .
go mod verify
test -z "$(git status --porcelain)"
go version -m "$OUT/nak" | grep -F 'vcs.revision=8b1c3c9403d5fdce9f8e7c77b6d6fc6f1b86302c'
go version -m "$OUT/nak" | grep -F 'vcs.modified=false'
sha256sum "$OUT/nak"
```

HOME verified both module caches and compared both clean binaries.
Each had SHA-256
`bd23121867b032fd8cc607a42fa2569f4f5f00e4d354d576be1bd427c174fc54`.
This identifies the test input on HOME. Verify the source and local
build independently before setting the expected digest on another host.

## Evidence

| Mode after `--nak` | Required observations |
| --- | --- |
| `--inbox` | One automatic credit, ordinary Send, two independent MCP readers, one Python return. Two gifts and two accepted publications. The pending original guest claim survives rollback. |
| `--binding-return` | One original gift before cold source loss. Fresh relay on restart. Restore the same pending guest return. Two identical publications of one gift on the second relay. Both signers and all three encrypted routes match. |
| `--delivery` | After the private return, stop the listener. Eight more payments through Send, each with the recipient offline. Ten gifts in total, 18 accepted publications, 16 original swap restores and no unaccounted change. |

Use the same arguments with the corresponding mode for each row. For
separate experiments with the [unsigned guest option](guest-automatic.md#reproduction)
use `--nak --inbox-both` or `--nak --binding-return-both` and the
`CAS_TEST_GUEST_SHA256` pin. Supply `"$GUEST_32_BIN" "$CAS_104_BIN"`
as the last two arguments. Keep that evidence separate from the native
signed pair.

Compare [automatic collection and restricted rollback](inbox-continuity.md),
[the interrupted return](historical-wallets.md#source-loss-during-the-private-return)
and [the change exercise](full-value.md). Check all fee counters, proof
identities, aggregate backing, exact deltas and the number of distinct
credits. Stop on an unexpected receipt, unanswered publication, pending
reservation or mismatched ledger. Preserve the original operation.

## Two NWC clients

For [#90](https://github.com/lightning-goats/cashu-address-server/issues/90)
run the [public reference service and clients](../../wallet/tests/offline/README.md#nip-47-and-external-pricing-control)
separately from the browser exercise. Connect the app SDK and independent
client to the same type of local relay using
[the loopback driver](../../wallet/tests/offline/protocol/loopback.mjs).
The service advertises each grant with a signed kind 13194. Both clients
use signed requests and encrypted responses over WSS. An extra subscription
checks the correlated signed reply to the second payment without decrypting
it. The caller has no reply subscription at that point. After reopening
the wallet and reconnecting, resubmit the same signed request and verify
the original payment proof. Check the reserve before and after retry.

Use the same clean relay pins as above and a private test directory in a
fresh unprivileged loopback-only namespace. Set `SOURCE` to this checkout,
`PATCHED` to the disposable patched Nutshell tree and `ISSUER_TESTS` to
the pinned Goats #223 `deploy/breez-reserve/tests` directory. Follow
the offline dependency setup, including the
[protocol lockfile](../../wallet/tests/offline/protocol/package-lock.json)
with SHA-256 `a7af6c2e7035d52ed2c43beb752fafc805da3761bb0268a2ddea74946a258429`.
The four direct versions and 45 total installed packages match the
earlier test tree. Check the resolved URLs and integrity fields before use.
Run the commands in a shell with no user wallet or signer environment.

```sh
set -eu
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
export HOME="$work" CAS_TEST_GUEST_RECOVERY=1
export CAS_TEST_NAK="$VERIFIED_NAK" CAS_TEST_NAK_SHA256="$INDEPENDENT_NAK_SHA256"
export PYTHONPATH="$PATCHED:$ISSUER_TESTS:$ISSUER_TESTS/../collector"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
  -nodes -days 1 -subj /CN=relay.invalid -addext subjectAltName=DNS:relay.invalid \
  -keyout server.key -out server.crt 2>openssl.log
protocol="$SOURCE/wallet/tests/offline/protocol"
node "$protocol/interop.mjs" "$PYTHON"
node "$protocol/secure-relay.mjs" "$PYTHON" interop
node "$protocol/interop.mjs" "$PYTHON" --nak
```

Require all six methods from both clients, restricted methods refused,
no second settlement, rejection of a changed request and revocation
across reopen. The wallet and issuer must both finish at 254 sats with
zero pending. The two **simulated external** invoice payments cost 1 sat
each in this pricing control. No real invoice was paid. Keep those fees
separate from the zero-fee Direct tests. Lifecycle state here is a test
flag. Actual foreground availability and attended invoice and zap tests
still need verification on the signed wallet.

## HOME results

All ten browser cases passed, five per PostgreSQL major. Run the
three standard cases with the signed native pair. For each major the
two additional `-both` tests used the separate unsigned #110 option.
The wallet pair and private listener are unsigned. The same 15 driver
files were checked before and after the serial runs.

| Browser path | Observed on PostgreSQL 16 and 18 |
| --- | --- |
| Inbox | Two gifts, two accepted publications. The recipient started at zero and re-spent the new sat. After revocation and the separate interrupted guest claim, 15/15 plus an untouched 15 sat zap matched 45 backed and outstanding. |
| Interrupted return | One gift and one accepted publication before loss. After cold restore, two accepted publications of the one original return on a new relay. Six fresh browser restores, 15/0 after recovery and 15/30 after both historical guest claims. |
| Offline delivery | Ten gifts and 18 accepted publications, including the initial private round trip. Each browser pair observed 82 incoming frames including replays. Both histories showed exactly ten transfers. Sixteen lost swap replies, 16 original restores, 3 sats of recovered change spent. Final 120/0 plus 30 unclaimed matched 150 backed and outstanding. |

All three paths reconciled with zero fees and zero outgoing reserve
payments. Replay counts can vary with reconnection timing. Compare the
original gift, spendable change and ledger in every case. Eight additional
non-browser controls passed, four per major, with the temporary directory
nested under another Git repository. These included the separate
positive-fee control.

Three clean TCP/TLS runs of the two NWC clients passed, as did the
ordinary interoperability and writer checks and five in-memory TLS
scenarios. Both clients covered all six methods. In every TCP/TLS run
the independent observer saw the signed encrypted reply. Reconnection
preserved the original result, the altered request was refused and
revocation persisted. Both external pricing controls charged the expected
1 sat each. These are simulated invoice costs outside the Direct trial.

## Boundaries

This local relay has no outside peers and does not exercise relay access
policies, authenticated public delivery, long-term retention or a public
network outage. Identities, approval server, signers and reserve settlement
are disposable. Independent operator verification and an approved real
participant remain separate.
