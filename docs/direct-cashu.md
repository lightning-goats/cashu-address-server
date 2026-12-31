# Direct Cashu resolver

The feature is off unless CAS_DIRECT_CASHU_ENABLED=yes. It requires the canonical apex https://lightning-goats.com and an explicit CAS_FIXED_FREE_OWNER and CAS_FIXED_FREE_ALIAS pair. The listener can keep enrollment and all public profile routes disabled. The resolver does not consume the older profile disclosure or NIP-05 settings. Migration 0026 creates an empty consent table and a scoped view without seeding or exposing any existing address.

- GET /api/v1/direct-cashu/<alias> returns JSON containing only address and direct_request after explicit consent. It uses the canonical route request already encrypted in PostgreSQL. The literal path is required, with no query string. The response is no-store, has exact wallet CORS for https://wallet.lightning-goats.com, and allows a credentialless GET. Opt-out, wrong alias, stale consent, suspension and ineligibility return an empty 404.
- POST /api/v1/account/direct-cashu/challenge requests the canonical one-use sign_url. POST to that exact /api/v1/account/direct-cashu?challenge=... URL with a NIP-98 authorization from the configured owner. Its exact JSON body binds alias, route_version and enabled, for example {"alias":"fixture-free","route_version":1,"enabled":true}. A valid opt-in or revocation returns 204. Use enabled=false with the current route version to revoke. The route accepts only the existing unambiguous, short-lived signed challenge format and rejects replay. Browser CORS only grants the exact wallet origin access to this signed POST.
- Route rotation immediately makes prior consent ineffective. Fresh consent is required for the new version. The application serializes consent changes with route changes on the owner account row. Grant scope is limited to the dedicated consent table and the encrypted route selected by its view. Existing direct wallet-route reads by cas_web do not gain access to encrypted requests.
- This is request discovery only. Sending still requires the wallet to validate the canonical address, same mint, sat unit, NIP-17 receiver/relay and P2PK lock before user confirmation. The resolver does not request invoices, dispatch gifts or spend proofs. Opt-out cannot retract an already fetched or copied public request.

## Disposable checks

On a dedicated local PostgreSQL 18 fixture using the pinned predecessor binary and no shared database:

```bash
TMPDIR=/dev/shm bash tools/postgres/test-direct-cashu-migration.sh /usr/bin "$verified_8d863a_binary"
```

For the full signed router test, use the repository's pinned Rust 1.101.0 toolchain and preloaded Cargo dependencies. The same runner can invoke it with a dedicated disposable SQLx socket and freshly provisioned roles:

```bash
TMPDIR=/dev/shm bash tools/postgres/test-direct-cashu-migration.sh /usr/bin "$verified_8d863a_binary" --signed
```

Run from a disposable namespace. The runner creates its own peer-authenticated Unix-socket-only PostgreSQL instance and explicitly overrides DATABASE_URL for the signed test. The migration-only path exercises PostgreSQL eligibility and grants without claiming HTTP signature coverage.
