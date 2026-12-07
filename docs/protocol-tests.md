# Protocol test evidence

## HOME disposable compatibility run

| Check | Result |
| --- | --- |
| Stock Android builder on JVM | Kotlin 2.2.21 compiles the tracked builder and Bech32 encoder from Cashu Wallet v1.0.2 at `46ae1d3b5565de29c23b3e030601566d12a37039`. The Rust parser accepts the emitted locked request and rejects the ordinary request. |
| Independent request format | Nutshell 0.22.1 at `3ab0137b0c6b214cecc2f883be606a668ae74e60` independently encodes the Android artifact as NUT-26. The parser returns the same route for both encodings. |
| Issuance | Nutshell with patches and fixtures from Lightning Goats `4c49683ca6365410a7d060e4f54a809577d525c3` serves three distinct 15-sat invoices for two recipients. The Rust library prepares the blinded outputs and signs the ordered claim with NUT-20. It verifies the mint invoice signature, configured signer, mainnet currency, exact amount, description digest and expiry. The mint rejects issuance before payment. After the response is discarded, NUT-09 returns the original promises. The Rust library rejects partial or reordered signatures and altered DLEQ evidence before releasing verified proofs. |
| Delivery and redeem | Node v24.13.0 uses the pinned Goats NIP-17 wrapper and Nostr bundle locally. Only the intended transport key decrypts each gift. The wrong spending key fails. Each right key redeems 14 sats at a fixture fee of 100 sat per thousand inputs. The Rust NUT-07 lookup IDs return ordered unspent states before redemption and spent states after redemption. Trying to spend the same proofs with fresh outputs fails. The reserve fixture observes zero outgoing payment attempts. |
| Direct same-mint Cashu | CAS adds its mint restriction to the Android builder artifact. Nutshell independently decodes the published request and checks the unchanged request ID, lock and Nostr transport. A sender spends 14 sats of existing proofs in a same-mint swap to make 13 sats of locked outputs. The recipient decrypts the local gift, verifies the DLEQ proofs and redeems 12 sats. A wrong key and a duplicate redemption fail. The reserve fixture observes zero additional invoice creations and outgoing payments during this step. |

The mint and reserve use disposable credentials and directories. The LN backend
simulates settlement. No relay is contacted and neither Android device behavior
nor iOS behavior has been tested on a device. The harness exercises the existing
project endpoint only inside the disposable reference mint. CAS requires its own
reviewed contract before staging.

The [stock-device checklist](wallet.md#stock-android-acceptance) covers live-wallet receipt, relay catch-up and repeat payments. NIP-61 and Primal NWC require separate client runs.

## Reproduce

Use separate disposable checkouts of the three revisions above. In the Nutshell
checkout apply `deploy/breez-reserve/mint/nutshell.patch` and
`deploy/breez-reserve/mint/runtime-deps.patch` from the pinned Lightning Goats
tree. Use Python 3.11 and run `poetry install --only main --no-root --no-interaction`
with `POETRY_VIRTUALENVS_IN_PROJECT=true` in that checkout. Install Kotlin 2.2.21
on PATH to regenerate fixtures. Then run these commands from the CAS repository.

```sh
tools/wallet-fixtures/generate.sh /path/to/wallet /path/to/nutshell
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
tools/postgres/test.sh /path/to/postgresql/bin
tools/protocol-harness/run.sh /path/to/lightning-goats /path/to/nutshell
```

The harness needs permission to bind temporary Unix sockets and uses Node 24 to
run the pinned wrapper. It runs with a clean environment and requires no wallets
holding funds, open ports or production credentials.
