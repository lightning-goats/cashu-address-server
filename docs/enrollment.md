# Signed wallet binding

The enrollment library issues a challenge URL under the configured HTTPS origin.
The client signs a kind 27235 NIP-98 event with the exact URL, POST method and
SHA-256 hash of the JSON body. The body supplies the wallet request, expected
route version and permission to display a mint-restricted direct request. Version
zero means first enrollment. This signature records the account owner's
authorization to bind the route. It provides no proof of control of the wallet's
spending key.

The PostgreSQL transaction consumes a challenge once, locks the account, checks
the expected version and commits the new immutable route. Registration assigns
the full canonical npub as a stable local part. A reserved collision fails
closed. Version changes preserve the free address, and tables reject historical
address owner changes or deletion of route versions.

The normalized, mint-restricted request is encrypted with AES-256-GCM. Associated
data binds it to the domain, owner, version and key identifier. An explicit
opt-in stores a clear copy for rendering. Serving code must select only the
current route's consent for public access. The previous request may have been
saved by third parties when it was public. Key provisioning, key-ring reads,
inbox authorization and browser sessions are pending.

To exercise the database invariants, run
`tools/postgres/test.sh /path/to/postgresql/bin` as a non-root user. The script
starts a disposable database on an owner-only Unix socket. Local verification
used PostgreSQL 18. CI uses PostgreSQL 16.


The [OpenAPI contract](openapi.yaml) describes the enrollment routes. The native
binary has two explicit commands. Set `CAS_DB_SOCKET`, `CAS_DB_USER` and
`CAS_DB_NAME` to a disposable PostgreSQL socket directory, role and database.
Run `cashu-address-server migrate` under the migration role and
`cashu-address-server serve` under the application role. For the latter set
`CAS_EDGE_ENDPOINT` to a fresh Unix socket path inside a restricted directory.
The server creates a mode 0660 socket and refuses to replace an occupied path.

Enrollment defaults off. In an isolated fixture set `CAS_ENROLLMENT_ENABLED=yes`,
`CAS_ORIGIN`, `CAS_MINT_URL`, `CAS_APPROVED_RELAYS` and `CAS_ROUTE_KEY_ID`. Put
a disposable 32-byte key at `CREDENTIALS_DIRECTORY/route-key`. The command
`tools/postgres/test.sh` verifies both settings on an actual Unix socket.
Publication through Nginx requires the ingress and abuse controls to be staged
and reviewed. The HTTP liveness endpoint reports process reachability.
