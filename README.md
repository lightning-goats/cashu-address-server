# Cashu Address Server

Cashu Address Server is a standalone project for turning Lightning address payments
and zaps into recipient-locked ecash. The intended first deployment uses the
Lightning Goats mint. Deployment settings belong to the operator.

The current development milestone is validating locked wallet requests and the
mint issuance contract. See the [implementation checklist](docs/progress.md)
and [deployment coordination](docs/deployment-coordination.md). The [protocol test report](docs/protocol-tests.md) includes fixture and harness commands.

The [wallet guide](docs/wallet.md) covers enrollment, payment options and recovery. It includes the stock Android and Primal acceptance checklist.

The [privacy and retention policy](docs/privacy-retention.md) describes data handling, mint trust, and operator review before public enrollment.

The [threat model](docs/threat-model.md) documents service boundaries, financial invariants, and controls to verify in staging.

Run the integration suite with `tools/postgres/test.sh /path/to/postgresql/bin`.
For the request parser alone, run `cargo test --locked --test locked_request`.
