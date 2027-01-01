# Cashu Address Server | From pilot to a two-wallet economy

**HOME master goal · 1 January 2027 · Version 1.0**  
Owner: Shane Antyr · Implementation lead: HOME · Independent verification: LG1

## The next milestone

Shane sends **one sat** from his wallet to Mitra’s Lightning Address. Mitra sees one additional spendable sat through authenticated MCP and sends that sat’s worth back to Shane’s Lightning Address. Both wallets finish at their starting balances. Neither participant pays a fee. No Lightning payment or Spark value transfer occurs. Both wallets can recover their transaction histories without duplicating a credit.

Shane uses the ordinary Send screen. Mitra uses her own authorized wallet connection. Each enters an address and amount. The wallet shows the recipient, actual debit, expected credit and zero fee before approval. Activity identifies Direct Cashu. This is an address payment, with no BOLT11 invoice, preimage or zap receipt.

This milestone takes precedence over further simulations and broad release work. The earlier HOME directive remains useful for test cases. This document supersedes its sequence. Keep the existing pilot operational. The plan authorizes development and isolated rehearsal only. Production changes, private enrollment, a spend grant and real transfers need explicit owner authorization for their respective scope.

## What counts as done

| Check | Required evidence |
|---|---|
| Independent control | Two separate wallets, keys, backups and authenticated routes. Shane controls his wallet. Mitra uses a dedicated wallet through a revocable grant. Neither can access the other’s private history or spend its funds. |
| Outbound leg | With starting spendable balances S and M, Shane sends 1 sat. After collection balances are S − 1 and M + 1. Mitra verifies the receipt through the actual MCP connection. |
| Return leg | Mitra prepares and sends exactly 1 sat to Shane under the approved allowance. After collection balances are S and M. Confirm both histories, one debit and one credit per leg, no outstanding reservation. |
| Cost and conservation | Both legs show zero sender, recipient, swap, claim, service and routing fees. The received sat can be spent at face value. No top-up, subsidy during transfer, external value dispatch or unexplained change to reserve backing, fee income or outstanding liabilities. |
| Durability | Reopen both wallets and reconcile. Show one logical entry per leg per wallet. Verify retries and destructive recovery cases in isolated staging against the same candidate. |
| Closure | Revoke the trial spend grant and verify it can no longer spend. LG1 signs off on redacted evidence. Record any limitation and the exact deployed versions. |

Require a real interaction by Mitra through her configured client for final acceptance. A test caller, a human acting for Mitra, a simulated balance or a successful relay acknowledgment counts only as rehearsal. If the client cannot connect, report exactly which capability or provisioning step is missing. Record “ready for attended trial” separately from “milestone complete.”

## Start from the current work

- [CAS at b85d232](https://github.com/lightning-goats/cashu-address-server/tree/b85d2327c6d75aa353718981b7c1d7735cfb8753) merged [#98](https://github.com/lightning-goats/cashu-address-server/pull/98). The 14 disconnected scenarios are regression specifications. The shipped PWA and CAS services did not change in that PR.
- [Lightning Goats at 43b57eb](https://github.com/lightning-goats/lightning-goats/tree/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad) merged [#221](https://github.com/lightning-goats/lightning-goats/pull/221) and [#222](https://github.com/lightning-goats/lightning-goats/pull/222). The accounting fix applies to new postings. It does not activate a zero rate or reconcile earlier records.
- Read [wallet acceptance](https://github.com/lightning-goats/cashu-address-server/blob/main/docs/wallet-acceptance.md), [offline wallet evidence](https://github.com/lightning-goats/cashu-address-server/blob/main/wallet/tests/offline/README.md), [reserve experiments](https://github.com/lightning-goats/lightning-goats/blob/main/deploy/breez-reserve/tests/zero-fee.md) and [the invitation hold](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7652570104). Check for newer evidence before relying on this baseline.

### First working session

1. Check applicable repository instructions, current branches, uncommitted work, deployment records, running versions and the latest issue comments. Preserve existing work. Compare main, private work and deployed artifacts. Record the actual issuer, keysets, fee policy, reserve, schema, worker roles, wallet and edge versions without collecting secrets.
2. Establish whether Shane’s pilot address and Mitra’s current identity can be used. Treat mitra@lightning-goats.com as a proposed alias only. Verify availability, reserved aliases, existing Nostr identity, actual MCP client capabilities and the wallet execution host. Preserve existing payout addresses, profile metadata and any balance. No public profile edits, identity rotation or automatic account enrollment.
3. Keep a checked-in status and handoff record in CAS docs with links to the sibling changes. Track owner, dependency, exact revision, test command, observed result, next action and blocker. Separate fixture, integrated staging, signed candidate and live evidence. Prepare updates for #1 and #89–92. Replace active client-specific instructions and titles with protocol acceptance, preserve historical results and unrelated settings. Prepare separate tracking items for the round trip, private wallet MCP and invoice backend work. Use established authorized coordination channels only.
4. Start the admission recovery regression immediately. In parallel, establish the smallest real wallet-to-MCP connection and inventory zero-fee migration needs. Do not spend another cycle extending an invented provider API.

## Delivery sequence

### 1. Make the second wallet recoverable

**HOME** reproduces the failure with native CAS, PostgreSQL, production-equivalent grants and a disposable issuer. Start before guest admission, admit the guest, receive ordinary and zap payments, rotate routes, restore the earlier checkpoint and reconcile subsequent authenticated records. Preserve verifiable original admission, owner, route version, eligibility and delivery identity in durable recovery evidence independent of the failed store.

Implement the migration, write path, recovery procedure and authenticated manual collection in the real services. Recover the original unspent entitlement once. Reject wrong-owner, ambiguous, conflicting, spent or unsupported history. Hold pending proofs for reconciliation. Never infer authority from today’s alias, reissue value, or automatically redeliver restored history. Document handling of old records without sufficient evidence.

**LG1** independently repeats the two-owner exercise through isolated HTTPS with packaged services and actual role grants. Verify admission hold, route isolation, private mint access, positive inbox load, backup freshness and rollback. Once a guest is bound, rollback must retain both owners and all obligations. A one-owner database rollback is unacceptable. Keep the invitation on hold until this passes.

### 2. Deliver zero-fee Direct Cashu in the actual wallet

**HOME** verifies #221 on the intended build and independently reconciles any prior mixed-keyset discrepancies before relying on recorded fee income. Preserve history. Document unresolved differences. Verify a zero-input-fee keyset, exact change, claims and repeat spending. Quantify its effect on other users and external pricing. Keep external service and routing charges separate. Never change existing proof terms retroactively.

For the pilot, use verified zero-rate proofs with a documented funding source. If old proofs need conversion, quote the cost separately, require a funded and authorized sponsor, bind exact inputs and outputs and recover both sides. Preserve the principal. Report legacy balances separately. Eligibility for the pilot does not establish free conversion for every wallet.

Resolve compatible same-mint addresses before invoice creation, with explicit recipient opt-in and a fresh route check at commitment. Use recipient-locked P2PK proofs and encrypted delivery. Persist the spend plan before submission and the original delivery before retry. Recover lost replies by querying and restoring the original operation. Track reserved, sent, pending collection and spendable states separately. Lock the milestone to internal-only routing with maximum fee zero. Reject incompatible destinations, revoked consent and unexpected fees without dispatch. No automatic Lightning fallback.

**LG1** verifies the signed build, switch of runtime settings with wallet assets, HTTPS route behavior, release manifest and rollback preserving in-flight transactions. Reproduce 1, 21 and 100 sat transfers both ways in staging. Include an offline recipient, lost replies, relay replay, crash/restart, concurrent sends, stale backup and re-spending the received one sat. Confirm exactly one balance change per operation and unchanged aggregate backing.

### 3. Give Mitra narrowly scoped wallet access

Use a private authenticated MCP adapter to the same wallet engine, reservations and history used by Send and NWC. Keep the existing public Lightning Goats MCP read-only. Keep spending keys under wallet control. Do not expose wallet secrets, connection strings or bearer tokens to the model. A Nostr identity or an Archon DID may identify the participant but does not confer spending rights.

Implement wallet information, spendable and pending balance, receipt/history lookup, payment preparation, authorized execution and status lookup. Bind the reviewed quote to the grant, wallet, destination, amount, zero fee, internal route, expiry and durable operation ID. Reject changes between review and execution. Handle duplicate calls and lost responses across restart. Provide explicit unavailability when the wallet is locked or disconnected.

Prove real client connectivity with read-only permissions first. For the attended return leg propose a short-lived, single-use grant limited to Shane’s verified wallet, **1 sat total**, **0 fee**, internal only, with no authority to change permissions or export keys. Activate only after specific approval. Test denial for other destinations, excess amount, replay, expiry, revocation and a competing spend. A new request ID must not reset the budget.

### 4. Rehearse together, then request the pilot decision

HOME supplies LG1 with immutable artifact references, migration and rollback steps, test cases, expected outcomes and redacted evidence locations. LG1 returns an independent pass/fail record for the identical candidate. If coordination is unavailable, leave a precise handoff and continue local work. Do not claim independent verification.

Perform the entire two-leg test on disposable funds first. Include a zero starting balance for the agent to prove that the incoming sat is spendable. Use an external payment control in staging only. Check issuer and reserve records independently of wallet UI. Isolate unrelated activity by operation and time window.

Present one concise readiness report covering changes, risk, proposed alias, exact candidate, backup and recovery evidence, rollback plan, funding, proposed authority and stop conditions. Identify each requested approval separately. After approval, verify deployed versions and bindings before the first live leg. Stop on any ambiguous result, fee, route change, unexpected credit or balance discrepancy. Reconcile the existing operation before trying anything else. Leave unrelated enrollment and public registration closed.

## Parallel work and later release gates

**NWC.** Implement the production connection manager against the versioned [protocol matrix](https://github.com/lightning-goats/cashu-address-server/blob/main/docs/wallet-acceptance.md). Verify NIP-44 v2, permissions, pairing, revocation, balance reservations and restart behavior across two independent clients. Cover get_info, get_balance, make_invoice, lookup_invoice, pay_invoice and the list_transactions history extension. Test QR and same-device pairing, real staging relays and locked, background and closed behavior. Require an attended ordinary payment and NIP-57 zap on the signed wallet candidate. No particular app is mandatory.

**Invoice settlement.** Preserve the current restriction for project-issued public BOLT11 invoices. The pinned Spark bridge lacks a verified way to irrevocably exclude an external winner and recover that decision. Supplying a preimage alone is insufficient. Keep invoice and zap intent intact. Never report Direct Cashu as a paid invoice. Record the limitation explicitly in NWC results and release criteria.

Prepare a precise provider capability question and compare supported Spark changes with an alternative invoice backend. Require authoritative status after lost replies, in-flight or partial payments, restart and late transfers. Evaluate liquidity, custody, availability, migration and accounting. Require issuer-enforced reservations, one decision shared with the ordinary claimant, durable entitlement and a matching payment proof before success. Keep existing invoices on their issuing backend. Do not switch providers or contact third parties as part of this plan.

**Public readiness.** Keep second invitation, standalone Free CAS, wallet release and general registration separate. Finish seed-only fresh-profile restore and spend, legacy encrypted vault and pending-operation recovery, physical signer and independent wallet tests, novice desktop/mobile use, capacity monitoring, support and rollback. Complete #92 with one authenticated entitlement and one payout while preserving external recipients. Defer paid tiers, broader agent spending and automatic reinvestment. None substitutes for the first two-wallet milestone.

## Required report at each handoff

Lead with the closest unfinished step to Shane ↔ Mitra. List what changed, what passed, what was simulated, what remains blocked and who acts next. Include commit and artifact identifiers, commands, sanitized balance deltas, fee totals, external dispatch count and rollback status. Exclude personal payment metadata, wallet credentials, seeds, proofs and preimages. Record the next operator decision only when the supporting evidence is ready.
