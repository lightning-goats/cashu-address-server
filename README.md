# Cashu Address Server

Cashu Address Server is a standalone project for turning Lightning address payments
and zaps into recipient-locked ecash. The intended first deployment uses the
Lightning Goats mint. Deployment settings belong to the operator.

The current development milestone is validating locked wallet requests and the
mint issuance contract. See the [implementation checklist](docs/progress.md)
and [deployment coordination](docs/deployment-coordination.md). The [protocol test report](docs/protocol-tests.md) includes fixture and harness commands.

Build and test the protocol library with `cargo test --locked`.
