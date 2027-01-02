# One sat each way · HOME handoff to LG1

**2 January 2027 UTC · Development only · Invitation on hold.** The nearest
gate is independent verification of the two-owner recovery packages and a
current paired financial restore. LG1 has reviewed source and run a partial
database exercise. HOME verified rehearsal signatures on the native
pair. Independent receipt and verification remain open. No current
protected recovery receipt covers all later activity. Keep the
current fixed pilot operating. The [master goal](CAS-Master-Goal-Mitra.md)
and [invitation hold](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7652570104)
remain in force.

## Decision for the first attended sat

**Hold.** A second wallet has yet to be approved. The public MCP remains
read-only. Use the [client-neutral card](https://github.com/lightning-goats/cashu-address-server/blob/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2/wallet/agent/README.md#instructions-for-an-authorized-agent)
only once the dedicated private connection is authorized and ready.
The proposed [alias](CAS-Master-Goal-Mitra.md#first-working-session)
still needs private confirmation. No general registration.

| In order | Who acts | Required before proceeding |
| --- | --- | --- |
| Independent review | LG1 | Verify the [signed pair](#reproducible-candidate-set) against the existing trust anchor. Record the [isolated two-owner result](#independent-verification) and any missing invitation cases. The two signatures expire 8 January 2027 at 21:28:19 UTC. |
| Recoverability | HOME and LG1 | Agree on a [fenced cutoff](#current-recovery-remains-a-separate-decision). Independently restore all later activity, obligations, signer and wallet history, issuer and reserve against it. Resolve old fee differences. Keep the incumbent running. |
| Candidate and funding | Owner | Approve exact versions, settings, edge and restricted rollback separately from fresh, fully backed zero-rate funding. A 100 ppk one-sat input cannot fund this test at zero fee. Keep legacy value separate. |
| Private access | Owner and intended participant | Approve the exact second identity, invitation and read-only pairing. Verify the five read tools and locked, disconnected and revoked states from the actual client. |
| First leg | Owner | Approve Send to the verified address. Private receipt reference and history must match. Confirm spendable changes of −1 and +1 with zero fees before any further authority. |
| Return and close | Owner, intended participant and LG1 | Approve a single internal 1 sat allowance to the verified original wallet, zero fee and at most five minutes. Approve execution separately. Require both starting balances, matching histories, zero remaining authority, no duplicate, outstanding work, fee or external dispatch. Obtain independent signoff. |

Stop at any mismatch or unknown outcome. Preserve the original operation
and follow the [rollback procedure](#decisions-stops-and-rollback). Record
only aggregate changes, tested revisions and the outstanding decision.
Keep payment references, signers and recovery records private.

## Baseline and gaps

| Evidence | What it establishes | What it leaves open |
| --- | --- | --- |
| [CAS main](https://github.com/lightning-goats/cashu-address-server/commit/08dd49d7db07b14f460620239e87e60b7da23a0a), [Goats main](https://github.com/lightning-goats/lightning-goats/commit/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad) | Delivery plan and offline controls. [#221](https://github.com/lightning-goats/lightning-goats/pull/221) changes new fee postings. [#222](https://github.com/lightning-goats/lightning-goats/pull/222) concerns licensing. | Neither checkout establishes what a service has loaded. No fee rate changed. |
| [LG1 handoff](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-8289095156) | December 17 issuer and reserve move to LG1. December 31 fixed wallet `c19b9c3de5d7`, inbox `25266b0f4085`, schema 28, web `1eed59dd`, other workers `a7c76143`. | Historical pins. Require a current version, role, configuration and edge comparison before any change. |
| January 1 public read-only comparison | Nutshell 0.22.1, active sat keyset at 100 input ppk. Wallet settings identify a fixed owner, Direct and automatic inbox. | A 1 sat proof at this rate cannot fund a zero-cost solo re-spend. No current zero-rate route, grant, second owner, client or active fee fix is established. |
| [Database checks by LG1](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290140492) | Partial recovery and role evidence. | No independent packaged run or paired issuer, reserve, journal, CAS and wallet restore. |

## Reproducible candidate set

The review branches share a base. Use #102 for the admission
history. Follow #104 for the packaged native services and #103 for
the wallet and listener. The #107 SDK driver, #109 inbox handling, #113
funding check and #114 reservation test build on the wallet branch.
The #106, #108, #111, #112 and #115 drivers exercise the native
branch. Although #111, #112 and #115 descend from #110, their
standard test modes use the signed schema 31 pair.
The [guest automation option](#optional-guest-collection--1-and-91)
requires the separate unsigned schema 32 experiment.

HOME compared #104 with #113 in an isolated source checkout. The
service, migrations, deployment files and native tests matched #104.
The wallet application matched #109 and the listener matched the
#103 package source. The default build, all 12 wallet and 4 listener
tests, `cargo fmt --all --check` and locked Clippy with warnings denied
passed. `bash tools/postgres/test.sh "$PG_BIN"` passed 40 Rust tests
on each major with six ignored. The separate combined source comparison
with #110, #112 and #109 passed 43 per major with six ignored. These
source comparisons have no release signature or activation authority.

Five ignored cases need separate local drivers. On the #104 and #113
source comparison the relay, webhook and private TLS drivers passed,
as did the physical restore, claimant journal and native mint tests.
The [systemd job at #104](https://github.com/lightning-goats/cashu-address-server/actions/runs/53196763555)
passed the sixth case, native membership checkout, on a separate
disposable runner. It used a CI build. LG1 still needs to verify the
signed archives independently.

Run the following tests in a disposable loopback environment. Run
the database commands once per major. The two source harness modes
require [their own older issuer pin](../protocol-tests.md#reproduce),
`31fc04ef0462062fedd65c3d5b9c7cf8d01999f6`, with the corresponding
patched test mint. They cannot establish the fee behavior of #223.

```sh
for component in relay-tls webhook-tls private-tls; do
    bash "tools/$component/test.sh" || exit 1
done
bash tools/postgres/pitr-test.sh "$PG_BIN"
bash tools/postgres/pitr-test.sh "$PG_BIN" --journal
bash tools/protocol-harness/run.sh "$GOATS_31FC04E" "$TEST_MINT" "$PG_BIN"
bash tools/protocol-harness/run.sh --guest-recovery "$GOATS_31FC04E" "$TEST_MINT" "$PG_BIN"
```

Use a clean checkout at **each indicated commit**. Compare SHA-256 against
these references after checking the independent trust chain. The established
signer signed the two native checksum files for isolated rehearsal only.
Verify signature validity, expected signer and target, detached checksum,
revision, deployment class and inventory before extraction. The MCP package
has a reproducible checksum only. No installation is authorized.

| Role and commit | Archive SHA-256 | Executable or wallet.js SHA-256 |
| --- | --- | --- |
| [CAS #104](https://github.com/lightning-goats/cashu-address-server/commit/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a) | `aa90ec49ea05c0045678661e758bd5c00ba59f2b3a093aee35a16a1f1a8660ce` | `11b6710709b639e97cd98d1edb5b0e5e74966abccbc868f54d3aa8428d0018b1` |
| [Restricted fallback #102](https://github.com/lightning-goats/cashu-address-server/commit/6501293ce45b1477cb5a1e5fe4780af2f2f2f0fd) | `e373dc065ea5696d0792f6bfafe79e2a410c8b9f43c9263ec2a9c2c0c13f231f` | `aba8174dc41f89753935b535b34844f0a89abf7c6bd7133f52035ae7f576a7d5` |
| [Generic MCP and wallet #103](https://github.com/lightning-goats/cashu-address-server/commit/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2) | `19abd6dd2d6bcdd7c61b9d03d9d6f75c2941a9b7706bc3110a0a3a66129a7f2d` | `04df5a3da1077084d17aabf1b9c9d8033bfe7b3e82b28a8d2aee882bb1933095` |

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
reserve payments. The journal and issuer remained available in this
positive-rate control.

The [#106 cold recovery drill](https://github.com/lightning-goats/cashu-address-server/blob/1234119d67dda547b4664b297feaabc48595afd7/docs/planning/paired-rehearsal.md)
uses the same native bytes and the [#223 Goats patches](https://github.com/lightning-goats/lightning-goats/commit/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c).
Use the driver at `1234119d67dda547b4664b297feaabc48595afd7` and
prepend `--paired` to the arguments above with `GOATS_F8B4AD9` as the
first checkout. The source process exited and the original directory
disappeared. On both majors the fresh issuer, journal, quote mapping and
funding fixture recovered both owners and the two historical receipts.
After the final restart the guest held 30 sats and the incumbent 15,
against 45 modeled backing and 45 liability. Zero fees or outgoing
payments. The checks refused stale issuance, a missing sat of backing,
exchanged funding identities and a stale spent ledger with unchanged totals.
See [initial results](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8291942471).
Reserve settlement, quote adapter and owner keys were synthetic.

The [combined recovery run](https://github.com/lightning-goats/cashu-address-server/blob/1234119d67dda547b4664b297feaabc48595afd7/docs/planning/paired-rehearsal.md#combined-browser-recovery)
uses `--coupled`, the same native packages, and the [wallet driver](https://github.com/lightning-goats/cashu-address-server/commit/7767b034e4f21ebb51c8b5bf8dc143aec0b3a2cd).
HOME passed both PostgreSQL majors. One recovered guest sat funded a
fresh browser wallet against the same issuer. The new browser identities
had their own test CAS cluster. After the return committed and lost its
reply, a physical backup with streamed WAL preserved both accounts,
addresses, encrypted routes and consents. In fresh profiles, two stale
encrypted backups discarded spent inputs and retained no authority.
The current pair restored the original output once and repeated one
identical gift. Two final restores showed both histories and 1/0 spendable
after the second cold restart. [Full results](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8292531119)
include two negative controls at each checkpoint. Substitute a spent
input or cross signed outputs without changing amounts. The independent
exchange witness must reject either change before starting an issuer.

The [#108 inbox and rollback drill](https://github.com/lightning-goats/cashu-address-server/blob/22d693e52d485b427082ec7fc3d2af92d84f11fc/docs/planning/inbox-continuity.md)
at `22d693e52d485b427082ec7fc3d2af92d84f11fc` keeps the same two
identities and CAS cluster throughout. Use `--inbox` with the Goats
checkout and arguments from `--paired`. Set `CAS_TEST_WALLET_ROOT`
to the clean [#109 driver](https://github.com/lightning-goats/cashu-address-server/commit/c879c868e716e261d8cd8d5858b2626131b05164)
at `c879c868e716e261d8cd8d5858b2626131b05164`. Set `npm_config_cache`
to a preloaded private cache covering both wallet lockfiles. The short
run also passed with #107 at `81ed158ead7d4281bff307b61f961eae4dd7f2c9`.
Use the corrected inventories. Earlier hashes at `bc6f256` depended on
the path of an external dependency directory.
The guide pins the linked and restricted wallet file inventories,
retirement worker and SDK dependencies. Both wallet variants are
unsigned isolated builds. The earlier #103 archive supplies the unchanged
listener. Its original frontend lacks automatic inbox support.

**Effect on the existing pilot.** The [linked and restricted builds](https://github.com/lightning-goats/cashu-address-server/blob/c879c868e716e261d8cd8d5858b2626131b05164/wallet/src/app.js#L86-L125)
both impose the internal-only policy on the whole build. They hide invoice
payments and show only zero-rate value as available. Removing the private
link still leaves those restrictions in place. Neither build is a replacement
for an existing full-service wallet. Preserve the existing origin, worker,
profile and payment options. Resolve any legacy pending work under its
original policy before changing a participant's build. Never open another
writable copy of a funded vault to test a new origin. A real candidate
requires independently reviewed delivery and bridge origins, signer,
account scope, inbox settings and matching browser policy.

[HOME results](https://github.com/lightning-goats/cashu-address-server/issues/99#issuecomment-8293216667)
on both majors showed a single automatic fixed-owner credit with no
automatic guest access. Direct went 15/0 → 14/1 → 15/0 with the guest
manual receipt untouched. Each checkpoint reconciled 45 test sats
backing, 45 outstanding, zero fees and no external payment. After
revocation the manual claim lost its reply. On locked profiles the
browser served only the offline message while disconnected. Reconnect
before retiring the worker. Both mismatched combinations of assets and
settings refused to open. The compatible restricted pair preserved both
histories and restored the pending 15 sats with the original four
signatures and no new swap. The separate zap remained unspent. This
is a functional inbox test. Host capacity still needs measurement.

With #109 and [`--inbox-pages`](https://github.com/lightning-goats/cashu-address-server/blob/22d693e52d485b427082ec7fc3d2af92d84f11fc/docs/planning/inbox-continuity.md#two-pages-of-signed-receipts)
both majors reached all 54 automatic receipts despite four injected
pending results and one HTTP 429. The 1 sat round trip took balances
810/0 → 809/1 → 810/0. Restricted recovery then yielded 810/15 with
15 in the separate unspent zap. All 59 swaps reconciled to the originals,
840 backed and outstanding, zero fees and no external payment. A short
run on 16 timed out starting the private test listener during concurrent
jobs, then passed unchanged with fewer jobs.

### Optional guest collection · #1 and #91

The [guest invitation matrix](https://github.com/lightning-goats/cashu-address-server/blob/8a19aa8c46012da47be5fc60d96a1e93dcfad807/docs/inbox.md#guest-recovery-gate-for-an-invitation-build)
also requires automatic collection of **new ordinary guest** receipts.
The signed pair allows only manual guest access. Direct Cashu receipt
by the guest is a separate path.

The [#110 opt-in](https://github.com/lightning-goats/cashu-address-server/blob/8a19aa8c46012da47be5fc60d96a1e93dcfad807/docs/planning/guest-automatic.md)
is a separate **unsigned** local package. Its source is
`8a19aa8c46012da47be5fc60d96a1e93dcfad807`. Two clean musl builds
were byte-identical. Archive SHA-256
`792354e66dcb45c8cf782da233e87ef17752ebaa64ec7ac29fd51960c1f686ab`,
executable SHA-256
`06dfa09063f98e3ec9cc0e766004ca9de558fef06bdb9d0fdd5ce39dcdd627b6`.
Keep it out of the original signed delivery.

HOME passed PostgreSQL 16 and 18 with these additional modes of
`bash tools/protocol-harness/packaged-guest.sh`. Reproduce with the
[specified checkouts and preconditions](https://github.com/lightning-goats/cashu-address-server/blob/8a19aa8c46012da47be5fc60d96a1e93dcfad807/docs/planning/guest-automatic.md#reproduction).

| Mode | Result |
| --- | --- |
| `--guest-automatic` | Three physical checkpoints with streamed WAL and a filtered logical restore. Zero automatic guest IDs returned after recovery. Both signed manual receipts remained collectible. |
| `--guest-transition` | Three older or excluded receipts stayed manual. Two pages yielded 51 new ordinary IDs. Duplicate imports gave no extra authority. #104 read the same schema 32 state on rollback. |
| `--inbox-both` | Automatic polling for both owners. The guest had zero at the start. Send and a private MCP return took balances 15/0 → 14/1 → 15/0 on 30 backing, zero fees and no outgoing payment. After revocation an interrupted guest claim recovered all four original outputs. Final balances 15/15 plus an unspent zap of 15 matched 45 backing and outstanding. |

An early prototype restored an automatic permission with a physical
backup. Migration 0032 now records that permission separately in an
unlogged table. Admission and financial records remain durable. Exclude
permission data from logical backups. A crash or failover can leave
existing receipts manual-only. Reconstructed history and zaps never
qualify. Keep the cutoff unset on recovery. For a restricted rollback,
retain schema 32, both owners and all obligations. Use the compatible
#104 reader with enrollment, guest automation and new Direct work disabled.

### Restore the original two wallets · #91 and #99

The [#111 historical wallet drill](https://github.com/lightning-goats/cashu-address-server/blob/759db17f64c59b4b8fff0e153e9d5f91b8c9eea6/docs/planning/historical-wallets.md)
at `759db17f64c59b4b8fff0e153e9d5f91b8c9eea6` uses one CAS history.
The [offline browser archive](https://github.com/lightning-goats/cashu-address-server/blob/759db17f64c59b4b8fff0e153e9d5f91b8c9eea6/docs/planning/inbox-continuity.md#packaged-browser-pair)
has SHA-256 `e520d968e5696869d8f5670204dc23d5b5632b493c8d5f241783f40dc2f4b8cd`.
It contains the two #109 static variants and worker retirement file.
Both full builds matched. The archive is unsigned and requires the
separate #103 listener and matching generated settings.

Run `--binding` with the original signed native pair. For the
separate optional case, run `--binding-both` with #110 and #104.
Use one immutable checkout and run each test separately. Concurrent
attempts produced timeouts and a rejected request during memory
pressure. An edit while a separate backlog script was running invalidated
its shell result. HOME's four serial packaged recovery runs passed
on PostgreSQL 16 and 18 with identical frozen test files.

Both signers enrolled before the Direct payment. The backup predates
the guest and both consents. After the one-use return, rotation and
source shutdown, replay kept both accounts and all three route versions.
Six clean browser profiles matched both original receiving requests.
The guest backup taken while the grant was unused lost that authority
on restore. Each stale wallet dropped a spent input. The current pair
retained the completed round trip at 15/0. The guest then signed for
the two original manual receipts. Final spendable balances were 15/30
against 45 backed and 45 outstanding, with zero fees or reserve sends.
The guest remained inactive and no Direct consent was restored.
This case completes the return before source loss. Keep #106 for the
interrupted return.

### Source loss during the return and payment of change · #91, #99 and #100

The [combined rehearsal](https://github.com/lightning-goats/cashu-address-server/blob/bb499d669212112d60dad0c5df9907ef86105787/docs/planning/historical-wallets.md#source-loss-during-the-private-return) in [#112](https://github.com/lightning-goats/cashu-address-server/pull/112)
extends the historical case. LG1 confirmed that #111 addresses the original
binding question at source level and requested this interruption. HOME
passed `--binding-return` with the signed pair on both majors. The separate
`--binding-return-both` with unsigned #110 and #104 passed on both too.

| Checkpoint | Fixed / guest spendable | Check |
| --- | --- | --- |
| Fixed credit | 15 / 0 | Guest starts empty. Both signers are distinct. |
| Ordinary Send | 14 / 1 | Two private SDKs verified the spendable receipt. |
| Return committed, response lost | 14 / 0 | One reserved. No gift. Revoke the consumed grant and disconnect. |
| Earlier backup and authenticated history | 14 / 0 | Original pending operation. One exact NUT-09 recovery. No restored grant or Direct consent. |
| Manual delivery twice | 15 / 0 | One original encrypted gift, one credit, two matched Direct references. |
| Historical guest claims | 15 / 30 | Six fresh profile restores in total. Issuer restarted with 45 backed and outstanding. |

A [separate ordinary Send run](https://github.com/lightning-goats/cashu-address-server/blob/bb499d669212112d60dad0c5df9907ef86105787/docs/planning/full-value.md) on 16 and 18 used
the same browser pair. After the one-use return, disconnect and stop
the private listener. Send 1, 21 and 100 each way. After the guest
receives 100, it sends 1 back from a larger input and receives 1 again.
All 3 sats of recovered change are needed to return the 100. Eight
offline deliveries required 16 exact restorations. Both histories
retained ten distinct Direct references. Final 120/0 plus 30 unclaimed
matched 150 backed and outstanding. Both trials used zero fees and
zero outgoing reserve payments. Keep the public invoice guard.

### Independent relay process

The [#115 relay procedure](https://github.com/lightning-goats/cashu-address-server/blob/9c7b8a18b286655a5a6e989e85b3dea0f088a0ec/docs/planning/loopback-relay.md)
keeps the same browser files, listener, native pair and #223 issuer.
Use the driver at `9c7b8a18b286655a5a6e989e85b3dea0f088a0ec`
and add `--nak` before `--inbox`, `--binding-return` or `--delivery`.
Supply the exact independent executable and browser archive pins.
The driver also verifies the patched issuer files before startup.
The relay uses only a loopback network and disposable data.

HOME passed all ten browser cases, five on each database major.
The three modes above used the signed native pair. Two cases used
the separate unsigned guest option. The offline delivery exercise on
each major recorded 10 distinct gifts, 18 accepted submissions and 82
incoming frames including replays. Both wallets retained ten matching
transfers. All 16 interrupted swaps recovered their original outputs,
including the change needed for the last 100 sat return.
Final balances and ledgers matched the [original delivery results](#source-loss-during-the-return-and-payment-of-change--91-99-and-100).
All Direct cases had zero fees and zero outgoing reserve payments.
The independent relay process does not establish independent LG1
execution, public relay availability or real client acceptance.

### Independent verification

**LG1** first verifies the detached signatures, then the complete
inventories and version pins. Report receipt, package verification
and isolated execution as separate outcomes. The native pair covers
schema 31. Keep the experimental unsigned build separate.

On authorized intake, check the exact six files against the independent
[package pins](https://github.com/lightning-goats/cashu-address-server/issues/91#issuecomment-8290512033).
Use the [native verifier from #104](https://github.com/lightning-goats/cashu-address-server/blob/f3e59179cf5ab6a64ee29619bd00b93b17d2d43a/tools/release/verify.py)
with SHA-256 `5730f2272cedbbfac62be951a7e746861cf9ae243388b1e6b4e18c15f2b375d0`.
Supply the receiver's existing independently authenticated keyring and
signer pin. From that reviewed checkout, run the two read-only checks
before any extraction. Keep the verifier output private.

```bash
set -euo pipefail
target=x86_64-unknown-linux-musl
for revision in f3e59179cf5ab6a64ee29619bd00b93b17d2d43a 6501293ce45b1477cb5a1e5fe4780af2f2f2f0fd; do
    archive="$INTAKE/cashu-address-server-${revision:0:12}-$target.tar.gz"
    python3 -IB tools/release/verify.py "$archive" --keyring "$KEYRING" \
        --fingerprint "$PRIMARY_FINGERPRINT" --revision "$revision" --target "$target"
done
```

Compare both returned hashes, revisions, signer and target against
the independent record. Check signature expiry and the rehearsal-only
designation. Stop on any discrepancy or expiration. Verification alone
does not authorize extraction, execution or installation.

Use the [recovery driver](https://github.com/lightning-goats/cashu-address-server/blob/bb499d669212112d60dad0c5df9907ef86105787/tools/protocol-harness/packaged-guest.sh)
at `bb499d669212112d60dad0c5df9907ef86105787` with a fresh process and disposable directory
for each row. Use the [isolated setup and wallet pins](https://github.com/lightning-goats/cashu-address-server/blob/bb499d669212112d60dad0c5df9907ef86105787/docs/planning/inbox-continuity.md#reproduce).
Run each on PostgreSQL 16 and 18, one at a time. Stop and retain the
failed result on any mismatch. Never repair a test by relaxing the
listener limits or switching a signed executable for a local build.

| Check on the signed pair | Goats source | Browser input | Required result |
| --- | --- | --- | --- |
| No flag | `43b57eb` | None | Role denials, 2 original guest sets credited at 14/15 each, restricted rollback keeps both owners |
| `--paired` | `f8b4ad9` | None | Cold restoration and substitution controls, 45 backed and outstanding |
| `--coupled` | `f8b4ad9` | `7767b03` and #103 | Interrupted return, separate browser history, final 1/0 |
| `--inbox`, `--inbox-pages` | `f8b4ad9` | #109 pair and #103 | 1 and 54 automatic receipts respectively, restricted recovery of the pending manual claim |
| `--binding`, `--binding-return` | `f8b4ad9` | #109 pair and #103 | Original signers and receiving requests, manual-only recovery to 15/30 |
| `--delivery` | `f8b4ad9` | #109 pair and #103 | 8 offline sends, 16 original restores, no lost change, final 120/0 |

HOME passed all 26 runs at the pinned #112 revision. Each major ran
the eight signed-pair cases above and five separate unsigned #110 cases
(`--guest-automatic`, `--guest-transition`, `--inbox-both`,
`--binding-both` and `--binding-return-both`). All 13 driver files
matched before and after the serial run. No independent execution is
claimed by these results.

Require zero fees in all zero-rate cases and zero external sends across
the matrix. Return aggregate results for #1 and #91, including revisions,
artifact hashes, tested database major, failed stage if any, balances,
fee totals, outstanding work and rollback outcome. Keep payment IDs,
routes, configuration, keys, proofs and logs out of the report.

### Current recovery remains a separate decision

No independent receipt here establishes recovery through the current
cutoff. A disposable test cannot extend coverage. Obtain approval before
fencing live writers, making a protected copy or restoring live data.
Keep the original stores intact. Use independent custody. Never connect
a restored copy of a live identity to any relay, provider or signer.

1. **LG1 and HOME** agree on one cutoff and list active writers on both
   sides. Record when new work stops, the last accepted operations and
   in-flight items. A timestamp alone cannot establish a common cutoff.
   Retain evidence for every operation through the boundary.
2. **LG1** verifies the [PostgreSQL restore](../disaster-recovery.md)
   against the recorded timeline and WAL target with replay paused.
   Compare the independent authenticated journal, both admissions, route
   changes, outstanding deliveries and claims. For a pre-guest snapshot
   require the original owner, key, route and payment evidence.
3. **The issuer and reserve custodian** checks [paired storage and
   continuity](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/docs/deployment/breez-wallet-mint-handoff.md#acceptance-solvency-and-restore)
   including SQLite WAL. Compare original keysets and terms, spent
   inputs and promises, paid but unissued amounts, outgoing principal,
   pending fees, settled fees and reserve obligations. Keep the reserve
   SDK single-owner. Use disposable proofs only for spending checks.
   Historical descriptions of live testing confer no authority here.
4. **HOME** verifies the [ledger and wallet inventory](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/docs/deployment/cashu-recovery-inventory.md)
   for every component involved in the cutoff. Match original journal
   and payment references across stores. Keep unrelated payouts and
   feeder operations disabled in the recovery environment. The wallet
   custodians independently check every existing vault, including its
   original pending operations. Restored permissions must be empty.
5. Record a private receipt with cutoff, coverage by store, exact
   revisions, integrity and reconciliation results, discrepancies,
   limitations and independent reviewer. Report only coverage, unresolved
   counts and verdict to the owner. Keep routes, proof material, keys,
   logs, recovery locations and payment identifiers private. Hold on any
   gap or conflict, even where totals agree. Retain all owners, reservations
   and outstanding claims on rollback.

### Zero-fee address payment · #89, #99 and #100

Use the [issuer controls](https://github.com/lightning-goats/lightning-goats/blob/43b57eb612cdad644feec2e4ab82ad3a3b98a4ad/deploy/breez-reserve/tests/zero-fee.md)
and [wallet build and test steps](https://github.com/lightning-goats/cashu-address-server/blob/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2/wallet/tests/offline/README.md#private-mcp-and-ordinary-send).
Use the CAS binary above as `CAS_BIN`. Supply the optional independent
Python reader. Use the [updated browser driver](https://github.com/lightning-goats/cashu-address-server/blob/7767b034e4f21ebb51c8b5bf8dc143aec0b3a2cd/wallet/tests/offline/README.md#separate-offline-delivery-run)
at `7767b034e4f21ebb51c8b5bf8dc143aec0b3a2cd` for the delivery and coupled recovery runs.
Keep the candidate built from the earlier pinned commit. Do not load any
production configuration.

```sh
bash wallet/tests/offline/mcp.sh "$PYTHON"
bash wallet/agent/candidate.sh "$OUT"
# Verify and extract as in the wallet instructions, then set CAS_MCP_BUNDLE.
bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
CAS_TEST_DELIVERY=yes bash wallet/tests/offline/mcp-browser.sh "$PYTHON" "$PG_BIN" "$CAS_BIN"
```

HOME passed the extracted wallet with the packaged CAS web role, PostgreSQL
16 and 18, two independent Chromium profiles, TypeScript SDK 1.32.3 and
Python SDK 1.26.0. Both started unauthenticated, followed the 401
challenge, discovered metadata, completed authorization with S256 and
the exact resource, and read the credited receipt. The first in-process
rehearsal used a TypeScript return. The separate listener test below
uses each SDK in turn. The wallet allowance stayed zero until local
approval in every run. Local HTTPS and WSS, route enrollment, consent, revocation,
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
[client-neutral test card](https://github.com/lightning-goats/cashu-address-server/blob/cb7d1b6bf90460aa737cf23d73d3900691b9c1b2/wallet/agent/README.md#instructions-for-an-authorized-agent)
when the actual participant is ready. The public MCP stays read-only.

The [#107 gateway trial](https://github.com/lightning-goats/cashu-address-server/blob/81ed158ead7d4281bff307b61f961eae4dd7f2c9/wallet/tests/offline/README.md#run-both-mcp-clients-through-the-packaged-listener)
uses the unchanged packages and a clean test checkout at
`81ed158ead7d4281bff307b61f961eae4dd7f2c9`. Start a separate
`serve.mjs` process behind temporary nginx, plus the test OAuth issuer.
Run the last browser command without `CAS_TEST_DELIVERY`, once with
`CAS_TEST_MCP_EDGE=yes` for TypeScript and once with
`CAS_TEST_MCP_EDGE=python` for Python. Use both SDKs and the pinned
versions in that guide. Both variants passed on 16 and 18.
[Locking interrupted access](https://github.com/lightning-goats/cashu-address-server/issues/100#issuecomment-8292696625)
and unlocking left the reader unavailable. A fresh file, separate consent
and approval were required. The Python trial retained a read-only
TypeScript connection throughout. Both paths returned to read-only mode
and refused further spending. Check the full quote on preparation. A
reviewed status contains only method, ID, state, amount and fee.

The [#114 reservation check](https://github.com/lightning-goats/cashu-address-server/blob/67f11cac9019be3ad8c528cc454ac5b4b2b88d62/wallet/tests/offline/README.md#two-nwc-grants-during-a-private-mcp-return)
uses `bash wallet/tests/offline/mcp.sh "$PYTHON" --shared`. Repeat
with `--send-first` instead. Three fresh runs passed per order. Both
callers queued for the same wallet revision before either could commit.
In a second unlock of the vault two NWC grants each saw 0 → 1,000 → 0
msat. Both invoice payments were refused before reservation, during
the lost reply and after reopening, including fresh signed request IDs.
The first Direct caller won. When ordinary Send won, MCP rejected
the stale review. Count only the MCP wins as agent returns. Each run
restored one original output and finished at 1/0, no outstanding work
and unchanged reserve calls. Check revocation and the stale backup.
Both NWC connections used one wire implementation and a local relay
fixture. The MCP client used the TypeScript SDK over HTTPS and the wallet
used WSS.

Separately, [ordinary Send with the recipient locked](https://github.com/lightning-goats/cashu-address-server/issues/99#issuecomment-8292008351)
passed at 1, 21 and 100 sats each way. Without any MCP grant this
second run recovered both committed swaps on every leg across restarts.
All retries reused the same encrypted bytes. Both profiles reconciled
six unique transfers with 12 swaps and 12 original restores. Each round
returned to 122 / 0, zero fees, no invoices and unchanged backing.

**Tested source of the single sat.** The [#113 test](https://github.com/lightning-goats/cashu-address-server/blob/6cb7be1f5714ec58bd2e260cd4130ea96d4bb505/wallet/tests/offline/README.md#a-new-sat-alongside-older-proofs)
uses this same #103 browser and listener with #104 and Goats #223.
It leaves automatic inbox off for the funding comparison. Keep the
separate #109 automatic-inbox results above. Run both gateway commands
with `CAS_TEST_PRINCIPAL=yes` and one fresh test store per run. The
driver refuses the older issuer writer before funding.

HOME ran both SDKs on PostgreSQL 16 and 18. All four variants and four
original controls passed. On the initial 100 ppk keyset the first wallet
held 1, 4 and 16 sat proofs. Ordinary Send could spend none of them at
zero fee. The isolated issuer activated a new keyset and reopened with
the original terms intact. A separate simulated inbound settlement
funded one P2PK-locked sat before either payment. The wrong wallet
could not import it. The right wallet credited 1 and a second import
added 0. The measured spendable balances were 1/0 → 0/1 → 1/0.
After Send a second 1 sat review still failed with 21 old sats held.
Four zero-rate swaps, no additional reserve calls, unchanged old proofs,
22 backed and outstanding. The trial requires a separate funding
decision even though this disposable setup passed.

**Funding gate.** HOME ran the mixed-input allocation, swap, melt and
sponsorship controls on [Goats #223](https://github.com/lightning-goats/lightning-goats/pull/223).
It also pins the observed state when leasing a pending melt status check.
Concurrent, delayed and immediate cases preserved one external fixture
dispatch and one fee posting. [The historical comparison](https://github.com/lightning-goats/lightning-goats/blob/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c/deploy/breez-reserve/tests/fee-evidence.md)
requires separate complete input and ledger exports. Its synthetic
discrepancies do not establish any historical production amount.
A zero-input-fee test
keyset passed 1, 21 and 100 sats both ways. An independent legacy control
preserved 122 sats with 3 separately funded sponsor sats. This is not a
sponsorship budget. Prefer a documented, fully backed 1 sat of fresh
zero-rate principal before either leg. Prove spend, receipt, change and
repeat eligibility on that exact issuer. Show legacy value separately.
No subsidy during either leg. Do not reprice old proofs or rely on
unreconciled historical fee balances. A new default active keyset can
change costs and fee income for unrelated wallets. Review scope, service
pricing, external Lightning fees, capacity and reserve backing first.

The [issuer reconciliation rule](https://github.com/lightning-goats/lightning-goats/blob/f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c/deploy/breez-reserve/tests/reconcile_input_fees.py#L55-L70)
rounds up once per operation after summing each input's ppk. At 100 ppk
the first 1–10 proofs cost 1 sat, 11–20 cost 2 and 21–30 cost 3.
With only zero-rate inputs each of those charges falls to zero. On a
mixed operation, 10 old inputs and 20 zero-rate inputs still cost 1 sat.
Four separately rounded one-input swaps at 100 ppk would cost 4 sats
in total if funded, exceeding the one-sat principal. The effect is per
input, independent of face value. This comparison excludes any routing
or service fee and holds other terms fixed. Project-wide revenue impact
requires the actual operation mix. Keep new issuance, sponsored conversion
and any change to default pricing separate in the operator decision.

## Decisions, stops and rollback

1. Keep the [proposed alias](CAS-Master-Goal-Mitra.md#first-working-session) unreserved. Verify eligibility,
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
   restricted rollback for the signed pair keeps schema 31, the new inbox
   and both owners while serving the previous compatible web package.
   For the experimental schema 32 build follow the separate rollback above.
   Retain multi-account wallet support even after removing the private
   bridge. Check the
   browser policy, runtime config, worker and encrypted state together.
   Never rewind to a one-owner database. Obtain LG1 review of aggregate
   evidence before closing.

## Separate work

- [#90](https://github.com/lightning-goats/cashu-address-server/issues/90) requires the [six-method matrix](../wallet-acceptance.md).
  MCP credentials and NWC grants are independent. In [#115](https://github.com/lightning-goats/cashu-address-server/blob/9c7b8a18b286655a5a6e989e85b3dea0f088a0ec/docs/planning/loopback-relay.md#two-nwc-clients)
  the SDK and separate wire client each passed six methods over a local
  TLS relay. Three runs preserved a signed response through caller
  disconnect and replay. Two simulated external invoice payments cost
  1 sat each. Public relay policies, real client availability and
  attended invoice and zap payments remain unverified.
- [#101](https://github.com/lightning-goats/cashu-address-server/issues/101) retains the public invoice guard.
  See the [evidence, unsent question and options](invoice-decision.md).
- [#92](https://github.com/lightning-goats/cashu-address-server/issues/92) keeps existing external recipients
  and requires one authenticated entitlement with one payout. The
  [#224 rehearsal](https://github.com/lightning-goats/lightning-goats/blob/0c5498ab668f7f4d7a2a9a7ffd32cab586276a95/docs/architecture/cyberherd-unclaimed-rehearsal.md)
  confirms a missing address currently earns zero gross. Two racing
  claims against an explicitly funded test record made one durable
  release decision. Actual funding policy, enrollment evidence, protected
  invitation and spendable payout verification remain open. No feeder
  action or payment follows from the fixture.
- Standalone Free, the invitation, an integrated wallet release and public
  launch each need their own decision. No operational approval is requested
  by this record.
