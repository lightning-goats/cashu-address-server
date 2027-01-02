# Ordinary Send after the one-sat MCP return

**Disconnected exercise for [#99](https://github.com/lightning-goats/cashu-address-server/issues/99).**
This uses the same two encrypted wallets, opted-in addresses, native CAS
processes, issuer and reserve fixture from funding through the last claim.
No approval for deployment, real payments, an invitation or broader
agent authority. Keep the public invoice guard.

## Reproduce

Follow the [offline inbox setup](inbox-continuity.md#reproduce) in an
isolated namespace with loopback only. Verify the signed #104 and #102
archives with the independent signer pin before extraction. Set the
same #109 checkout and #103 MCP listener, browser, SDK and offline npm
variables. Build and compare the [browser pair](inbox-continuity.md#packaged-browser-pair)
and export `CAS_TEST_WALLET_PAIR`. Run one case at a time on each
PostgreSQL major with a private test home.

```sh
bash tools/protocol-harness/packaged-guest.sh --delivery \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CAS_104_BIN" "$CAS_102_BIN"
```

1. Sign both route consents. Issue eight fixed-owner ordinary payments,
   a fixed-owner zap and a guest ordinary payment at 15 test sats each.
   Use the packaged browser and signed automatic inbox to collect just
   the first eight. The other two remain unspent at every checkpoint.
2. Begin at 120/0. The fixed owner uses ordinary Send for one sat.
   Both SDK clients must confirm the credited receipt. Only a verified
   one-use, one-sat grant permits the private return. Revoke and disconnect
   after the balances reach 120/0. Stop the private listener before
   increasing the test amounts.
3. Use the [ordinary wallet controls](../../tools/protocol-harness/full-value.mjs)
   in both directions at **1, 21 and 100 sats**. At review and commitment
   resolve the original verified route. Check exact debit, net credit and
   zero fee. Each pair starts and ends at 120/0. The guest can use
   only what it received. During the 100 sat case, send 1 sat back
   from a larger input. Restore the change, receive 1 sat from the
   fixed owner and use the entire guest balance for the final return.
4. Lock and unload the recipient before each send. Withhold the sender's
   response only after the issuer commits. Require a reservation, close
   the page and reopen the same vault. Restore the original outputs.
   Publish the same encrypted gift twice on the local relay. Reopen the
   recipient and replay each matching gift twice. Interrupt the recipient
   after commitment and recover again on reopen. Compare the two histories
   and require no remaining reservation. A relay acknowledgment or sender
   balance alone cannot prove spendable credit.
5. The [issuer check](../../tools/protocol-harness/full_value.py) compares
   every original input and signed output against a separate witness.
   Require exactly 16 additional swaps and 16 exact output restores.
   Check each transaction's input and output sums, actual change, keyset
   fee counter, outstanding value, spent membership and backing. Keep
   the separate zap and guest receipt out of the eight sends. Reopen the
   issuer on its final ledger after stopping the original process.

## Expected spendable balances

| Checkpoint | Fixed owner | Guest |
| --- | ---: | ---: |
| Start after the private return and revocation | 120 | 0 |
| Ordinary 1 sat | 119 | 1 |
| Return 1 | 120 | 0 |
| Ordinary 21 sats | 99 | 21 |
| Return 21 | 120 | 0 |
| Ordinary 100 sats | 20 | 100 |
| Guest sends 1 and recovers change | 21 | 99 |
| Fixed owner sends 1 back | 20 | 100 |
| Guest spends all 100 | 120 | 0 |

Compare **ten** distinct Direct references in both histories, including
the first two legs through Send and MCP. The guest's 1 sat spend from
100 must use an input larger than 1. The final 100 sat input set must
consume all its remaining value. Across all eight later deliveries the
sum sent is 246 sats. Every sat crosses two swaps, once at each wallet.
Add the eight original 15 sat collections, the first four 1 sat swaps
and all observed change to get the cumulative swap input total. This
reuse of funds leaves 150 sats backed and 150 outstanding throughout,
including 30 sats still unclaimed.

## HOME result

On PostgreSQL 16 and 18 the packaged #109 pair and verified #104 and
#102 inputs reached all nine checkpoints. Each run spent 3 sats of
change in the final return. The issuer recorded 619 sats of cumulative
inputs across 28 swaps. The 16 restores repeated the original signed
outputs without another swap. Both histories retained the same ten
references, with 120/0 spendable before shutdown. A cold issuer restart
confirmed 150 backed and outstanding, zero fees and zero outgoing
reserve payments.

The initial run checked the balance too early after disconnect, while
the wallet was still checking its proofs. Wait for the computed amount
and verify the pending display separately. A simpler six-leg control
passed on 16 using exact denominations with **zero change**. It could
not show change recovery. The two intervening 1 sat sends in this
version make that recovery necessary.

## Limits

The normal signed-session limits apply. Allow time for each browser
to reconnect. Stop on any mismatch. For a separate relay process and
browser WebSockets over TLS, see the [loopback relay exercise](loopback-relay.md).
The [cold historical recovery](historical-wallets.md)
and [interrupted MCP return](paired-rehearsal.md#combined-browser-recovery)
cover different failure points. Signer, relay, authorization server,
settlement and backing are disposable. Independent LG1 verification and
attended acceptance remain separate.
