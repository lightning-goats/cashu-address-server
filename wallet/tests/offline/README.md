# Disconnected wallet tests

These tests use synthetic identities, an in-memory IndexedDB implementation,
disposable encrypted wallets and a temporary patched Nutshell SQLite mint.
The wallet modules run in Node. The Cashu SDK makes its usual JSON requests
through a test-only fetch function, an anonymous process pipe and the issuer's
ASGI router. No port, service, user wallet or provider account is needed.

## Direct transfers

Use a clean offline test directory with Node supporting Web Crypto and Web
Locks, the wallet lockfile dependencies, and the additional test dependency
pinned here. With cached packages, run `npm ci --offline --ignore-scripts
--no-audit --no-fund` in both the wallet root and this directory. Set
`PATCHED` and `PYTHON` as in the
[issuer fixture](https://github.com/lightning-goats/lightning-goats/blob/089dfcecd396bbe9695dcb2d58cc0bf63cfd7dbc/deploy/breez-reserve/tests/zero-fee.md).
Set `ISSUER_TESTS` to that revision's `deploy/breez-reserve/tests` directory.
From here run

```sh
PYTHONPATH="$PATCHED:$ISSUER_TESTS" node direct.mjs "$PYTHON"
```

The two accounts exchange 1, 21 and 100 sats both ways. Each leg exercises
an address lookup, exact review, missing swap reply, vault reopen and mint
restore. A relay double refuses delivery before storage, stores without
acknowledging and then accepts a retry of the identical encrypted event.
The original recipient comes back online and recovers a lost redemption
reply. Duplicate events and a stale encrypted backup must add no credit.
The assertions cover the actual wallet writer, balances, Activity, mint
liability and simulated reserve call counts. Never log the pipe or payloads.

A relay double cannot establish WebSocket delivery, browser storage or
background availability. These tests do not exercise the CAS deployment,
a public Lightning invoice, or a release artifact. They cannot authorize
an internal melt or a change to fees.
