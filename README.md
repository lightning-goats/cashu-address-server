# Cashu Address Server

**Receive Lightning payments and Nostr zaps as Cashu ecash locked to your wallet.**

Cashu Address Server (CAS) gives a compatible [Cashu](https://github.com/cashubtc/nuts) wallet a reusable Lightning address such as `alice@example.org`. A sender pays with an ordinary Lightning wallet. The recipient can be offline when the payment arrives and collect the ecash when their wallet reconnects.

The project grew out of [Lightning Goats](https://github.com/lightning-goats/lightning-goats), where people send sats to feed goats and the project distributes operator payouts as locked ecash. CAS generalizes that payout mechanism so other communities, creators and mint operators can offer addresses on their own domains.

> **Development status.** Signed enrollment, Lightning and zap payment flows, locked issuance, private delivery, and recovery have passed disposable integration tests. Stock-device acceptance, the HOME mint adapter agreement, and lg1 staging are still open. Use disposable test funds. [Implementation checklist](docs/progress.md) · [Protocol test results](docs/protocol-tests.md)

## How a payment works

Imagine Alice wants to receive tips at `alice@example.org`. She registers a reusable **locked ecash payment request** from her wallet. It tells the server which public key can spend her ecash and where to deliver it. Alice keeps her private keys.

Bob can now pay Alice from an ordinary Lightning wallet. The flow below is exercised with disposable accounts and a test mint.

```mermaid
sequenceDiagram
    participant Bob as Bob's wallet
    participant CAS as Address server
    participant Mint as Cashu mint
    participant Relay as Nostr relays
    participant Alice as Alice's wallet
    Bob->>CAS: Resolve alice@example.org and request an invoice
    CAS->>Mint: Request a Lightning mint quote
    Mint-->>CAS: BOLT11 invoice
    CAS-->>Bob: Return invoice
    Bob->>Mint: Pay over Lightning
    CAS->>Mint: Confirm settlement and claim locked outputs
    Mint-->>CAS: Blind signatures
    CAS->>Relay: Deliver encrypted, recipient-locked proofs
    opt Payment included a valid zap request
        CAS->>Relay: Publish a signed zap receipt
    end
    Alice->>Relay: Retrieve the message when online
    Alice->>Mint: Redeem proofs with her spending key
    Mint-->>Alice: Fresh ecash
```

Only the original payment crosses Lightning. Issuance and redemption happen at the same mint. Mint fees can affect the amount Alice can spend.

For a regular Lightning payment, the server sends no public zap receipt. For a zap, the invoice commits to the original signed zap request and the server publishes the receipt after confirming settlement.

## What the wallet needs

The reference client is [Cashu Wallet v1.0.2](https://github.com/cashubtc/wallet/tree/v1.0.2). Other wallets can interoperate through the same protocols.

| Capability | Purpose |
| --- | --- |
| [NUT-11](https://github.com/cashubtc/nuts/blob/main/legacy/11.md) pay-to-public-key (P2PK) | Only the holder of the designated spending key can redeem correctly locked proofs. |
| [NUT-18](https://github.com/cashubtc/nuts/blob/main/18.md) payment requests | A reusable request supplies the spending condition and delivery details. |
| [NIP-17](https://github.com/nostr-protocol/nips/blob/master/17.md) private messages | The wallet retrieves encrypted proofs from its chosen Nostr relays. |
| Automatic receipt from a trusted mint | The wallet can redeem incoming proofs without manual approval for each payment. |

In the reference Android wallet, add the operator's mint, enable automatic receipt, then open **Settings → Locked Ecash → Receive Locked Ecash**. The resulting amountless request is the one CAS expects during enrollment. An ordinary unlocked request lacks the required spending condition. Adding the mint alone does not tell a wallet where to find incoming proofs.

The wallet can keep its existing Lightning address provider. Sending payments remains a wallet function. If the wallet supports [Nostr Wallet Connect](https://github.com/nostr-protocol/nips/blob/master/47.md), users can pair it directly with a compatible Nostr client. CAS does not need the connection secret.

## Trust, privacy and recovery

There are three distinct responsibilities.

- **The wallet controls spending.** Once the mint issues correctly locked proofs, possession of the delivery message alone is insufficient to spend them. Never give an address server a seed phrase, private spending key or Nostr secret key.
- **The address operator controls routing.** Users rely on the operator to return the right invoice and prepare the right recipient lock. The server's [NUT-20](https://github.com/cashubtc/nuts/blob/main/20.md) quote authorization key is separate from the wallet's spending key. Binding issuance to the intended outputs is an important part of the [proposed mint interface](docs/mint-interface.md).
- **The mint holds the backing funds.** Users depend on its solvency and availability. The address service can see incoming payment amounts, timing and delivery information. Public zaps also expose information on Nostr.

A relay acknowledgment only confirms that a relay accepted a message. Reliable recovery requires retaining the original locked proofs and redelivering them safely if the wallet misses the message. A seed phrase alone may be insufficient to recover a payment the wallet never received.

## What has been tested

The [disposable integration harness](docs/protocol-tests.md) exercises the following behavior with a patched Nutshell mint and simulated Lightning settlement.

- Parse requests produced by the Android wallet's locked-request builder and an independent Nutshell encoding. Reject ordinary unlocked requests.
- Issue directly into recipient-locked outputs and restore the original signatures after a lost response.
- Encrypt and decrypt delivery messages locally, reject the wrong spending key and prevent a second redemption.
- Enroll two independent accounts through local Nginx, settle two ordinary invoices and a signed zap in the simulated reserve, and redeem each payment with the intended spending key.
- Reproduce original proofs after a disposable PostgreSQL point-in-time restore and reopen an encrypted recovery file offline.

These tests use local fixtures. Live relay delivery, physical-device behavior and production deployment still need separate verification.

## Development

Use the Rust toolchain specified in [rust-toolchain.toml](rust-toolchain.toml). To run the locked-request parser tests, use this command.

```sh
cargo test --locked --test locked_request
```

For PostgreSQL-backed tests, put the PostgreSQL 16 binaries on PATH and run the disposable cluster fixture. The [protocol test guide](docs/protocol-tests.md) gives pinned dependencies and commands for the mint integration.

```sh
PATH="/usr/lib/postgresql/16/bin:$PATH" tools/postgres/test.sh /usr/lib/postgresql/16/bin
```

| Document | What you'll find |
| --- | --- |
| [Implementation checklist](docs/progress.md) | Completed work and upcoming milestones |
| [Mint interface](docs/mint-interface.md) | Quote creation, authorization, issuance and recovery requirements |
| [Protocol tests](docs/protocol-tests.md) | Reproduction commands, observed results and test limitations |
| [Wallet guide](docs/wallet.md) | Enrollment, payment options, recovery and device acceptance |
| [Threat model](docs/threat-model.md) and [privacy policy](docs/privacy-retention.md) | Trust boundaries, data handling and verification needed before public enrollment |
| [Dependency audit](docs/dependency-audit.md) | Advisory review and browser attribution |
| [Deployment coordination](docs/deployment-coordination.md) | First deployment, responsibilities and rollout tracking |

## Roadmap

- Rehearse [Lightning addresses](https://github.com/lnurl/luds/blob/luds/16.md), [NIP-05 identifiers](https://github.com/nostr-protocol/nips/blob/master/05.md), and [NIP-57 zaps](https://github.com/nostr-protocol/nips/blob/master/57.md) with the approved HOME mint interface and lg1 ingress.
- Verify repeated offline receipt, automatic redelivery, and portable recovery on the stock wallet. Check direct Cashu and [NIP-61 nutzaps](https://github.com/nostr-protocol/nips/blob/master/61.md) with their respective compatible wallets.
- Rehearse the optional aliases, memberships, creator payment pages, stream overlays, webhooks, and custom domains with isolated staging credentials.

Lightning Goats is the first intended deployment. The aim is to keep the server independently deployable with configurable branding, domains and compatible mint integrations.

## Contributing

Wallet interoperability reports, recovery tests and protocol reviews are especially welcome. Browse the [open issues](https://github.com/lightning-goats/cashu-address-server/issues) or submit a focused pull request with reproducible tests.

For wallet reports, include the wallet version, platform, request encoding and expected behavior. Use synthetic examples. Keep real payment requests, tokens, credentials and private logs out of public issues. Report security vulnerabilities privately to the maintainers.

## License

[MIT](LICENSE)
