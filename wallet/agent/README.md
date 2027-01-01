# Private Direct Cashu wallet for MCP

**Isolated review only.** Keep the existing pilot running. Do not install the
archive on a live edge. No registration, production pairing, grant, keyset
change, conversion, invoice, payout or real transfer is authorized here.

The private resource serves one registered OAuth client, one subject and one
explicitly linked wallet per instance. Any agent with the required MCP and
OAuth support can use that contract. Use a dedicated wallet and a separate
registration for another agent. No vendor account, chat identity, Nostr
identity or prompt confers wallet authority. The public Lightning Goats MCP
has no route to this process.

## Connection contract

Use [MCP Streamable HTTP](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)
over HTTPS and [MCP authorization](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization).
The resource accepts a single JSON-RPC request per POST at `/mcp` and returns
JSON. It has no server-initiated stream or sessions. The discovery response at
`/.well-known/oauth-protected-resource/mcp` and the root equivalent advertises
the exact HTTPS resource and the external authorization server. The initial
401 requests only `wallet:read`. A client unable to perform discovery may use
an approved preconfigured OAuth client. Never paste a token into chat.

An operator must provide a trusted TLS gateway and a separately managed OAuth
authorization server. Require authorization code with PKCE S256, exact redirect
URIs, resource indicators, short-lived audience-specific signed access tokens,
explicit scopes and independent revocation. No password, client secret or
authorization server private key belongs in this service. The launch command
is `node wallet/agent/serve.mjs "$PRIVATE_SETTINGS" "$NEW_OWNER_FILE"`.
Provide a restricted directory outside the web root for both files. The
second file must not exist. Use a dedicated unprivileged identity and serve
only `wallet/dist` as static content. The gateway must preserve the original
Host, Origin and WebSocket upgrade, limit requests, and exclude headers,
bodies, queries, frames and payment metadata from logs and traces. Keep the
loopback backend inaccessible to other users.

The settings file has these fields. No live configuration is supplied.

| Field | Requirement |
| --- | --- |
| `port` | Integer from 1024 to 65535. The process listens on IPv4 loopback only. |
| `resource` | Exact canonical HTTPS URL ending in `/mcp`. The dedicated host also serves `/wallet-link` over WSS. |
| `issuer` | Exact HTTPS issuer URL including any trailing slash. |
| `jwks` | Local public verification keys with identifiers and algorithms. Only ES256, EdDSA or RS256 signing keys. Rotate pins through the operator. |
| `walletBinding` | Exact 64-hex wallet binding from Settings, verified privately before creating the file. This is a commitment to the vault ID, owner and mint. A different wallet refuses the file. |
| `subject`, `clientId` | The one approved subject and registered client. The access token must include `iss`, `sub`, `client_id`, exact scalar `aud`, `iat`, `exp` and space-separated `scope`, with `typ=at+jwt` and lifetime at most one hour. |
| `walletOrigin` | Exact trusted HTTPS wallet origin for the browser link. |
| `browserOrigins` | Optional array of permitted HTTPS origins for browser MCP clients. Default empty. No cookies. |
| `allowReturn` | Omit or set to false for read-only. A separate operator decision is required to set true even for an eligible client. |

OAuth authorizes access to the resource. The bridge verifies the token and
passes a scoped principal digest, expiry and typed tool arguments to the
wallet. It never forwards bearer tokens or arbitrary client metadata. The
operator retains trust in the gateway, authorization server, pinned resource
process, wallet origin and device. Local JWT verification cannot see an
issuer-side revocation until expiry. Revoke in the wallet and close the link
immediately when access must stop. Stop the private listener if needed.

## Client compatibility

A compatible remote agent needs Streamable HTTP, a pre-registered OAuth
client with an exact callback and support for the selected issuer. A user
agent may complete the redirect in a different process. The MCP client must
check state, use PKCE S256 and request the exact resource in both exchanges.
Use the service address only in the approved connector settings. Configure
no credential in the model prompt. Do not configure the public MCP as a
wallet proxy.

The [offline exercise](../tests/offline/README.md#private-mcp-and-ordinary-send)
uses the TypeScript and Python SDKs. Both start without a token and discover
the read-only scope. A client that cannot discover metadata, use the
registered callback or request the exact audience must stop at that step.
A reader can use read-only access until expiry, disconnection or
revocation. It never needs a return grant to verify a receipt. No
specific chat product, client brand or participant is required to rehearse
these checks.

## Operator attendance

1. Verify the approved wallet build and runtime settings together. The staged
   build requires `internalOnly`, `directCashu`, `privateAgent` and
   `multipleAccounts` true and an exact relay match. A service owner must
   review the real WSS origin, relay, signer and automatic inbox settings as
   a separate build. The sample has an unresolvable bridge and no automatic
   CAS inbox. It cannot replace a deployed custody wallet.
2. Unlock the dedicated wallet. In Settings select the fresh private file
   locally and connect. Its random secret expires after five minutes and is
   consumed once. Dispose of it privately. Never expose this file to the agent.
   The wallet opens WSS outbound. A failed pairing cannot install a reader.
   Locking or closing the page stops the link. Reconnection requires a fresh
   file from a restarted instance. The same reader lasts up to one hour.
   Reconnection does not renew an allowance. A restored backup drops access.
3. Start with read-only consent. Confirm the actual agent sees only the five
   read tools. Compare its verified spendable amount, pending state and direct
   history with the unlocked wallet. Check locked and disconnected behavior
   before considering spend access. Stop if there is an unexplained entry,
   unavailable wallet, any reservation or no active zero-rate output keyset.
4. For an independently approved disposable round trip, start at 1 and 0.
   Use ordinary Send to review a verified, opted-in address. Confirm debit 1,
   credit 1 and all fees 0. Require the second wallet's independent credited
   receipt and spendable 1 before authorizing a return. In Activity, compare
   the private receipt reference on each device. It commits to the mint and
   exact original set of locked proofs. Local operation IDs differ. Do not
   publish references or include them in a report. A match identifies this
   transfer, without authenticating a sender's identity. Missing or ambiguous
   references, including older history without a reference, require review.
5. Only under separate specific approval, enable the service return capability,
   pair again with the same principal, and authorize the two extra OAuth scopes.
   The wallet owner verifies the destination and 16-digit hexadecimal spending
   fingerprint out of band, reviews the full route and approves one 1 sat
   transfer with zero fee. The comparison uses the complete spending key,
   transport key, mint, address and request ID at review and commitment. The
   display fingerprint is a short cross-check. The grant lasts at most five
   minutes within the read session. A new request ID cannot extend it.
6. Verify credit in the receiving wallet. Reopen both profiles and compare
   spendable balances, one debit and one credit each, no outstanding work,
   fees, backing and dispatch counts. Revoke spending and verify denial.
   Revoke all access, end OAuth consent and close the listener. Retain the
   encrypted wallets, histories and pending plans for recovery.

## Instructions for an authorized agent

This is a test card for a future attended session. It grants no permission.

- Use only your private configured wallet connection. Verify that the initial
  tools are `wallet_info`, `wallet_balance`, `wallet_history`, `wallet_receipt`
  and `payment_status`. Stop if spend tools are available before separate
  consent. Start with `wallet_info`,
  `wallet_balance` and `wallet_history`. A locked or disconnected wallet is
  unavailable. Never ask for a seed, credential, connection URI, pairing
  file or signing material.
- Check `zero_rate_ready`, `spendable_sat`, `other_sat`, `reserved_sat`,
  `pending_incoming_sat` and `pending_operation`. Other sats are excluded from
  this route. History contains at most 20 Direct Cashu entries with local
  operation IDs. Look up the new incoming entry with `wallet_receipt` using
  its `operation_id`. Require an exact, unique `receipt_reference` match
  with the sender's private Activity entry. Time, amount, position and local
  IDs cannot identify a transfer across wallets. Never return the reference
  in a public message. Report credit only if the new 1 sat entry is credited
  with 0 fee and your verified spendable balance increased by exactly 1 sat.
- Stop and wait for explicit instructions. If a one-use return is approved,
  use `prepare_payment` with one lowercase UUID as `request_id`, the exact
  approved `address` and integer `amount_sat` of 1. Reuse that request ID
  for a lost preview. Check `method=direct_cashu`, destination, actual debit 1,
  expected credit 1, fee 0 and expiry. Do not substitute a zap or invoice.
  Check `wallet_info` again. Only `allowance=reviewed` with `remaining_sat=1`
  allows a return under that review. `expired` and `stale_review` require
  the owner to disconnect, pair again and make a fresh local decision.
  Never use a new request ID to replace an expired or changed review.
- Only execute the reviewed `operation_id` while the approval is valid.
  Use `payment_status` with the same ID after any lost response. Never start
  another operation to resolve an uncertain one. `reviewed` expires within
  60 seconds. `reserved`, `pending_delivery`, `pending_collection` and
  `reconcile` require reconciliation. `redeemed` is issuer evidence of spent
  locked proofs. Require separate recipient confirmation of spendable credit.
  Report only aggregate results through the approved channel.
- Stop on changed terms, nonzero cost, inconsistent balance, expiry, refusal,
  missing evidence or loss of connectivity. Request operator review. After
  revocation confirm zero remaining allowance. Do not seek more permissions.

## Recovery and rollback

The encrypted IndexedDB vault and Web Lock are the same ones used by Send.
Approval consumption and the blinded send plan commit together before the mint
request. A retry may restore the same outputs or retransmit the saved encrypted
gift. It cannot construct another debit. If the mint reports unspent inputs
and no restored send outputs after ambiguity, keep the reservation pending.
Do not release it merely because a timeout elapsed. Neither reader access
nor an unused grant is restored from backup. A disconnected agent cannot
operate the wallet unattended.

On failure, revoke access and stop new admissions and dispatches. Preserve
both vaults, browser profiles, CAS records, exact route history, issuer and
reserve state. Reconcile in-flight operations under the same IDs and verify
the ledger independently. Use a tested compatible build with its own matching
runtime settings. Never downgrade financial state, overwrite a newer vault or
return a bound two-owner system to a one-owner backup. The recovery and
invitation gates in [#91](https://github.com/lightning-goats/cashu-address-server/issues/91)
remain open. See [offline checks](../tests/offline/README.md).
