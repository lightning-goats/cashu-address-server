# Recover both wallets from before guest admission

**Invitation on hold.** This isolated test for [#91](https://github.com/lightning-goats/cashu-address-server/issues/91)
and [#99](https://github.com/lightning-goats/cashu-address-server/issues/99)
uses one CAS database history. Its only physical backup predates the
guest, both Direct consents and both guest receipts. After restoring it,
can the original two browser vaults still identify their payments, and can
the original guest collect both obligations once without reenrolling?

## Reproduce

Use the [isolated inbox setup](inbox-continuity.md#reproduce) including the
offline npm cache, #109 wallet at `c879c868e716e261d8cd8d5858b2626131b05164`,
#103 listener and both SDKs. Use the [same static inventory checks](inbox-continuity.md#wallet-assets).
Run this test checkout as an unprivileged user in an empty network namespace
with loopback only. Use separate private scratch space. Do not use real
wallets, accounts, material from a real backup or a production database.
The test creates disposable signing keys, vaults and passphrases in the
same scratch area. They are deliberately recoverable by the fixture.
Never export that directory or use this arrangement for real custody.

First build the [browser pair](inbox-continuity.md#packaged-browser-pair)
and set `CAS_TEST_WALLET_PAIR` for the packaged run. Use the independently
verified [signed native pair](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290512033).
Run one rehearsal at a time, separately for each PostgreSQL major.
This command only needs the original schema 31 native packages.

```sh
bash tools/protocol-harness/packaged-guest.sh --binding \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CAS_104_BIN" "$CAS_102_BIN"
```

For a separate experiment use the [schema 32 guest option](guest-automatic.md#reproduction)
at [8a19aa8](https://github.com/lightning-goats/cashu-address-server/commit/8a19aa8c46012da47be5fc60d96a1e93dcfad807).
Its native package is unsigned and excluded from the signed handoff.
Check the source, complete build and inventory independently. The digest
below identifies HOME's isolated executable.

```sh
export CAS_TEST_GUEST_SHA256=06dfa09063f98e3ec9cc0e766004ca9de558fef06bdb9d0fdd5ce39dcdd627b6
bash tools/protocol-harness/packaged-guest.sh --binding-both \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$GUEST_32_BIN" "$CAS_104_BIN"
```

## What to check

1. The [native driver](../../tools/protocol-harness/historical_wallets.py)
   records the fixed wallet's signed receiving request and one 15 sat
   payment. Verify a physical backup with streamed WAL. Only then admit
   the guest and enable Direct for both. Both original wallet requests
   come from the browser vaults. Compare the complete encoded request.
   Even the relay URL's trailing slash matters.
2. Issue a guest zap. With schema 31, issue the guest ordinary receipt
   too. Neither is automatically collected. With schema 32, require both
   signed polling sessions and defer the ordinary guest payment until
   after the return, revocation and closure of both profiles. The guest
   starts with zero spendable sats in either case.
3. Use the fixed owner's automatic receipt, ordinary Send, private
   TypeScript and Python MCP readers and the Python return. Compare both
   Direct references. Check the unused, destination-bound 1 sat grant
   against the actual downloaded guest backup before use. Revoke, deny
   a second spend and disconnect. Save both current encrypted backups.
4. Rotate the guest route from version 1 to 2. The original receipts
   still belong to version 1. In schema 32, require one eligible ordinary
   receipt before rotation and none afterward. Capture the authenticated
   history. Close the source services and issuer. Remove the source
   cluster with its private workspace on process exit. Verify an unchanged
   inventory of the recovery set before and after the second process.
5. Restore the **pre-guest** database. Require one account, one route and
   no consent. Refuse a guest record without the signed history. Restore
   the original two accounts, address assignments and all three encrypted
   route rows, comparing against the originals. The guest must stay
   inactive. Reject a wrong alias. Import each record twice and run only
   the claimant to recover the original obligations. Require zero
   restored guest automation permissions on schema 32. No public profile
   or Direct consent may appear.
6. With new work paused, run the restricted web reader and compatible
   inbox. Require 404 for enrollment, guest discovery, callback and
   Direct lookup. The original spent fixed receipt must return 409 and
   cross-owner exports must return 404. Compare both original guest
   proof sets before redemption.
7. The [browser driver](../../tools/protocol-harness/historical-wallets.mjs)
   creates **six** empty profiles. Verify both wallet bindings and exact
   receiving requests on every restore. Check the re-encrypted vault for
   removal of agent access before reconciling proofs. Each stale backup
   must drop one spent input. Use the current pair for signed listings
   and manual claims. Only the guest can collect its ordinary and zap
   receipts. Back up again and verify the final pair, both references
   and activity counts. Require no grant, pending amount, address lookup
   or sent gift during recovery. Both spent exports must now return 409.

| Checkpoint | Fixed / guest spendable sats | Issuer check |
| --- | --- | --- |
| Fixed credit | 15 / 0 | 15 sats in cumulative swap inputs |
| Verified outbound | 14 / 1 | 17 |
| Return and revocation | 15 / 0 | 19 |
| Stale pair, independently checked and discarded | 14 / 0 | Still 19 |
| Current pair | 15 / 0 | Still 19 |
| Both original guest receipts claimed | 15 / 30 | 49 |
| Final pair in empty profiles | 15 / 30 | Still 49 |

The two stale backups were taken at different points. They demonstrate why
an old vault cannot be assumed to contain later change. Keep the current
pair and later activity when reconciling. The cumulative input count
includes re-spending and is independent of backing. During Direct the
fixture has 45 sats backing on schema 31 and 30 on schema 32. At recovery
both have 45 backing, 45 outstanding, three original issuances, zero fees
and zero outgoing reserve attempts. Compare spent inputs and signed outputs
by identity at each financial checkpoint. Hold any discrepancy.

## Rehearsal conditions

HOME saw timeouts and a rejected signed setup request during overlapping
browser runs under memory pressure. In a separate backlog run all browser
checks passed but the shell failed when its script changed during execution.
Discard those results. Use one immutable checkout and run one case at a
time. Keep the normal server limits and proof checks. Stop on an unknown
result in an attended trial. Disposable retries use fresh test histories.

## Source loss during the private return

To interrupt the same payment after the guest's swap commits, use the
same verified packages and `CAS_TEST_WALLET_PAIR`. Keep the same
network isolation, test wallets and dependency pins as above.

```sh
bash tools/protocol-harness/packaged-guest.sh --binding-return \
  "$GOATS_F8B4AD9" "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" \
  "$CAS_104_BIN" "$CAS_102_BIN"
```

For a **separate** run with the unsigned schema 32 option, repeat
the `--binding-both` setup and use `--binding-return-both`. Do not
mix the binaries or restore permission data from a logical backup.

1. Require the private TypeScript and Python readers to observe
   the 1 sat spendable guest receipt at 14/1. Pair again under
   the separate disposable approval. Here the TypeScript SDK
   [executes the return](../../tools/protocol-harness/pending-return.mjs).
   Verify the price at review. Drop the committed swap response.
   The original operation must report 1 sat reserved, 0 spendable,
   no fee and no returned gift. Deny another request, revoke the
   consumed grant, deny execution and disconnect. Confirm both
   current backups still show only the outbound reference.
2. Preserve the blinded output and its signature commitment in the
   private trial inventory. The guest route is rotated after the
   outgoing swap. Shut down the original processes and reconstruct
   the original identities and all three encrypted route versions
   from the earlier database and authenticated later history. Keep
   new work closed. Compare the independent exchange history with
   the issuer ledger, including the 18 sats in spent inputs.
3. Restore and discard both stale vaults. Restore the current pair.
   Require the guest's exact pending operation ID in the decrypted
   wallet and no restored agent access. Check the original outputs
   before checking the remaining wallet proofs. Require one NUT-09
   restore with the original keyset, amount, blinded message, output
   position and signature. The recipient still has 14, the guest 0.
   No new lookup, commitment, approval, grant or gift is allowed here.
4. After reconciling the restored wallet, manually release the
   existing recipient-locked gift and repeat that delivery. Compare
   the complete encrypted publications. Only the original fixed
   recipient may redeem it. Check 15/0, the matching second reference
   and 19 sats in cumulative inputs. The active controller remains
   disconnected. This action finishes delivery of an existing
   commitment. Do not authorize a fresh payment or resolve an alias
   to replace the recipient.
5. Recover the same two unspent guest obligations as in the first
   drill. In the last two clean profiles check 15/30 and require one
   sent entry and one retained delivery for that original return ID.
   Check 49 sats in cumulative inputs with 45 backed and outstanding
   across another issuer restart. Keep all operation data private.

## Limits

The first two modes complete the return **before** source loss. The
two interrupted modes keep the original bindings throughout. Use the
[other interrupted return](paired-rehearsal.md#combined-browser-recovery)
for a separate post-enrollment browser cluster and its read-only
relink. Use [inbox rollback](inbox-continuity.md) for an interrupted
claim and [ordinary Send](full-value.md) for spending change with
the recipient offline. The browser talks to an isolated TLS edge with
a disposable issuer. Signing devices, OAuth issuer, relay, settlement and
reserve are fixtures. Independent LG1 execution, a current protected
restore, approved zero-rate funding and the attended client remain open.
No deployment, identity change, invitation, real allowance or transfer.
