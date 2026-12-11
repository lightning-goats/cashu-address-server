# Deployment coordination

The [deployment issue](https://github.com/lightning-goats/cashu-address-server/issues/1)
is the durable handoff record for release owners, artifact digests, rollback,
verification and open gates. The [current pilot pins](native-staging.md#current-lightning-goats-pilot)
link to the deployed artifacts and acceptance evidence.

LG1 owns CAS, HTTPS, capacity, route parity and rollback. CAS runs on native
systemd with a restricted Nginx Unix socket and local PostgreSQL. HOME owns
the mint, reserve, private claimant and journal interfaces, and the paired
recovery evidence. The claimant uses the existing private transport with
verified mTLS and scoped credentials.

Project coordination owns joined browser acceptance and the release decision
packet. The operator authorizes changes to production scope and operates
live payment and restore checks. Keep wallet keys, spendable proofs and
private payment identifiers out of the public issue.
