# One sat each way · HOME handoff to LG1

**1 January 2027 · Development only · Invitation on hold.** The nearest
gate is independent verification of the two-owner recovery packages and a
current paired financial restore. LG1 has reviewed source and run a partial
database exercise. It has no independently trusted copy of this package
pair. No existing recovery receipt covers all later activity. Keep the
current fixed pilot operating. The [master goal](CAS-Master-Goal-Mitra.md)
and [invitation hold](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7652570104)
remain in force.

## Baseline and gaps

| Evidence | What it establishes | What it leaves open |
| --- | --- | --- |
| [CAS main](https://github.com/lightning-goats/cashu-address-server/commit/08dd49d7db07b14f460620239e87e60b7da23a0a), [Goats main](https://github.com/lightning-goats/lightning-goats/commit/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad) | Delivery plan and offline controls. [#221](https://github.com/lightning-goats/lightning-goats/pull/221) changes new fee postings. [#222](https://github.com/lightning-goats/lightning-goats/pull/222) concerns licensing. | Neither checkout establishes what a service has loaded. No fee rate changed. |
| [LG1 handoff](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-8289095156) | December 17 issuer and reserve move to LG1. December 31 fixed wallet `c19b9c3de5d7`, inbox `25266b0f4085`, schema 28, web `1eed59dd`, other workers `a7c76143`. | Historical pins. Require a current version, role, configuration and edge comparison before any change. |
| January 1 public read-only comparison | Nutshell 0.22.1, active sat keyset at 100 input ppk. Wallet settings identify a fixed owner, Direct and automatic inbox. | A 1 sat proof at this rate cannot fund a zero-cost solo re-spend. No current zero-rate route, grant, second owner, client or active fee fix is established. |
| [Database checks by LG1](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290140492) | Partial recovery and role evidence. | No independent packaged run or paired issuer, reserve, journal, CAS and wallet restore. |

## Reproducible candidate set

Use a clean checkout at **each indicated commit**. Compare SHA-256 against
these references after checking the independent trust chain. Test signatures
and a reproducible checksum alone do not establish operator trust. No
binaries or signing authority accompany this note.

| Role and commit | Archive SHA-256 | Executable or wallet.js SHA-256 |
| --- | --- | --- |
| [CAS #104](https://github.com/lightning-goats/cashu-address-server/commit/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a) | `aa90ec49ea05c0045678661e758bd5c00ba59f2b3a093aee35a16a1f1a8660ce` | `11b6710709b639e97cd98d1edb5b0e5e74966abccbc868f54d3aa8428d0018b1` |
| [Restricted fallback #102](https://github.com/lightning-goats/cashu-address-server/commit/6501293ce45b1477cb5a1e5fe4780af2f2f2f0fd) | `e373dc065ea5696d0792f6bfafe79e2a410c8b9f43c9263ec2a9c2c0c13f231f` | `aba8174dc41f89753935b535b34844f0a89abf7c6bd7133f52035ae7f576a7d5` |
| [Generic MCP and wallet #103](https://github.com/lightning-goats/cashu-address-server/commit/ad3f98a670e0efaa47d662a03137f3966ac510b9) | `6234c2c818e7a0329df372a4390dfdf3bbd7387f49a9b9047edce2a46c4c6567` | `04df5a3da1077084d17aabf1b9c9d8033bfe7b3e82b28a8d2aee882bb1933095` |

### Admission and recovery · #1 and #91

HOME reproduced the missing post-checkpoint admission on schema 28 with
`bash tools/postgres/test-admission-boundary.sh "$PG_BIN"`. On the candidate use
[the admission procedure](https://github.com/lightning-goats/cashu-address-server/blob/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a/docs/planning/guest-recovery.md)
and [packaged instructions](https://github.com/lightning-goats/cashu-address-server/blob/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a/docs/planning/packaged-guest.md).
The additive migration is 0031. Compare migration inventories before use.
A conflicting or incomplete admission, key history or authenticated
journal must be held. Never reconstruct an old owner from a current alias.

```sh
bash tools/protocol-harness/packaged-guest.sh "$GOATS_43B57EB" \
  "$NUTSHELL_WITH_TEST_VENV" "$PG_BIN" "$CANDIDATE/cashu-address-server" \
  "$FALLBACK/cashu-address-server"
```

HOME passed PostgreSQL 16 and 18 with disposable settlement. Both physical
backups plus WAL preserved the incumbent and allowed owner-only export of
both original historical guest receipts after rotation. One final redemption
per guest set across the shared issuer. Each paid 15 gross and credited
14 at 100 ppk. Three original issuances, zero replacements, zero outgoing
reserve payments. Distinct positive-rate control. The surviving journal
and issuer do not prove a disaster restore of the entire system.

**LG1** needs trusted access to both exact packages, then an independent
isolated repeat with owner isolation, role denials, recovery, pending
and spent controls, grant checks, positive inbox load and restricted
rollback. Record pass/fail and stop at the first discrepancy. Before any
invitation, both operators need independent custody and a demonstrably
fresh restore of all coupled stores and recovery material. Keep records
of the high-water marks and reconciled obligations off the failed store.

### Zero-fee address payment · #89, #99 and #100

Use the [issuer controls](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests/zero-fee.md)
and [wallet build and test steps](https://github.com/lightning-goats/cashu-address-server/blob/ad3f98a670e0efaa47d662a03137f3966ac510b9/wallet/tests/offline/README.md#private-mcp-and-ordinary-send).
Use the CAS binary above as `CAS_BIN`. Supply the optional independent
Python reader. Do not load any production configuration.

```sh
bash wallet/tests/offline/mcp.sh "$PYTHON"
bash wallet/agent/candidate.sh "$OUT"
# Verify and extract as in the wallet instructions, then set CAS_MCP_BUNDLE.
bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

HOME passed the extracted wallet with the packaged CAS web role, PostgreSQL
18, two independent Chromium profiles, the TypeScript SDK and a Python
read-only SDK. Local HTTPS and WSS, route enrollment, consent, revocation,
a disposable patched mint and actual encrypted wallet writes were exercised.
Signing devices, public ingress, relay, OAuth issuer, funding and reserve
were fixtures. These pins describe an isolated staging candidate. Its
unresolvable link host is intentional.

| Stage | First / second spendable sats | Evidence |
| --- | --- | --- |
| Start | 1 / 0 | Distinct owner, receiving key, profile and consent. Wrong-wallet pairing refused. |
| Ordinary Send | 0 / 1 | Verified receipt via private MCP. Consent removed during review prevented commitment. |
| Approved fixture return | 1 / 0 | One-use grant, both profiles reopened, one debit and one credit each. Revocation denied further execution. |

Measured window totals are two gifts, four swaps, zero fees, zero
reservations, zero invoice or public profile writes, unchanged backing and
no external dispatch. A separate equal-value transfer tested exact receipt
matching. A separate interruption test recovered a lost swap reply and
resent only the original encrypted gift. Both tests rejected stale reviews.
No agent-specific setup, key or authority is implicit. Use the
[client-neutral test card](https://github.com/lightning-goats/cashu-address-server/blob/ad3f98a670e0efaa47d662a03137f3966ac510b9/wallet/agent/README.md#instructions-for-an-authorized-agent)
when the actual participant is ready. The public MCP stays read-only.

**Funding gate.** HOME ran the mixed-input allocation, swap, melt and
sponsorship controls on the patched Goats source. A zero-input-fee test
keyset passed 1, 21 and 100 sats both ways. An independent legacy control
preserved 122 sats with 3 separately funded sponsor sats. This is not a
sponsorship budget. Prefer a documented, fully backed 1 sat of fresh
zero-rate principal before either leg. Prove spend, receipt, change and
repeat eligibility on that exact issuer. Show legacy value separately.
No subsidy during either leg. Do not reprice old proofs or rely on
unreconciled historical fee balances. A new default active keyset can
change costs and fee income for unrelated wallets. Review scope, service
pricing, external Lightning fees, capacity and reserve backing first.

## Decisions, stops and rollback

1. Keep the proposed participant alias unreserved. Verify eligibility,
   availability and both identities privately. Preserve existing profiles,
   signer roles, balances, rewards and payout addresses. Never infer control
   from the address alone. No changes to the public registration allowlist.
2. After independent review, obtain separate approval for the exact service,
   wallet and issuer changes and their rollback, any provisioning or funded
   conversion and the single private invitation. Verify loaded revisions and
   the signed bindings before proceeding.
3. Obtain permission to pair the dedicated unlocked wallet with a private
   registered MCP client over authenticated HTTPS. Start with `wallet:read`
   only. Test balance, history, receipt, lock, disconnect and revocation.
   This is the same capability check for any agent. Use the actual intended
   participant for attended acceptance.
4. Approve each live leg explicitly. Confirm the first spendable receipt
   before requesting the return. Approve the return grant separately. Its
   ceiling is one use, 1 sat total, 0 fee, exact verified return route,
   Direct only, five minutes maximum and a review lasting at most 60 seconds.
   No permission editing, key export, invoice substitution or fallback.
5. Stop on any mismatch, stale review, fee, rate, identity or route change,
   missing acknowledgment, pending state or ledger discrepancy. Reconcile
   the original operation. Freeze admission and new dispatch, revoke wallet
   access and retain both vaults and all financial obligations. The tested
   restricted rollback keeps schema 31, the new inbox and both owners while
   serving the previous compatible web package. Never rewind to a one-owner
   database. Obtain LG1 review of aggregate evidence before closing.

## Separate work

- [#90](https://github.com/lightning-goats/cashu-address-server/issues/90) requires the [six-method matrix](../wallet-acceptance.md).
  MCP credentials and NWC grants are independent. Attended invoice, zap
  and real relay behavior remain unverified.
- [#101](https://github.com/lightning-goats/cashu-address-server/issues/101) retains the public invoice guard.
  See the [evidence, unsent question and options](invoice-decision.md).
- [#92](https://github.com/lightning-goats/cashu-address-server/issues/92) keeps existing external recipients
  and requires one authenticated entitlement with one payout. A Direct
  payment alone cannot establish a reward or authorize a feeder action.
- Standalone Free, the invitation, an integrated wallet release and public
  launch each need their own decision. No operational approval is requested
  by this record.
