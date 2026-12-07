# Private payment inbox

The native `inbox` command binds `CAS_INBOX_ENDPOINT` in a restricted
directory. The edge forwards its POST routes only when
`CAS_INBOX_UPSTREAM` points to that Unix socket. The inbox process uses its
own scoped database role and `delivery-handoff-key`. It has no mint claimant,
relay signer or wallet route keys.

1. POST `{"action":"list"}`, `{"action":"export"}` or `{"action":"retry"}`
   to `/api/v1/inbox/challenge`.
2. Sign a NIP-98 POST event for the returned URL and the exact body bytes.
   Submit the signed event with the body. Each challenge is short-lived and
   single-use.
3. The list action accepts an optional `before` operation cursor, based on the
   previous response's `next_before`. Export and retry require the payment's
   `operation`. Responses carry private no-store and no-referrer headers.

The inbox checks ownership of each payment against the owner frozen at
admission. Suspension does not revoke access to existing paid proofs. Lists
contain status, proof-state observation time and relay ACK count. They never
contain proof secrets.

Export rechecks the mint and emits a standard Cashu V3 text token made of
original proofs currently observed unspent. An unavailable or incomplete
mint response yields a temporary error. Spent and pending proofs remain in the
durable encrypted record. Import into a wallet that holds the original P2PK
spending key. Keep the wallet seed or imported spending key separately from
the token. Receiving a token on a new phone does not transfer the original
wallet key.

Retry schedules a fresh proof observation for the current verified transport. It
cannot create a new payment, bypass the proof check or change the spending key.
Retries are rate-limited per payment. Portable encrypted file export remains pending.

## Verified transport recovery

Enable `CAS_INBOX_RETARGET_ENABLED=yes` only after staging. Configure the same `CAS_APPROVED_RELAYS` on the inbox and delivery workers. The owner can select **Send to a new inbox** for an issued payment and paste a reusable **Receive Locked Ecash** request from the recovered wallet. The recovered wallet must use the original P2PK spending key. Its Nostr receiving identity needs access to a compatible signer. If that identity cannot sign, the owner can still export the locked proofs and import them with the original spending key.

Request a challenge with `{"action":"retarget"}`. POST `{ "operation": "...", "wallet_request": "..." }` to the canonical challenge URL. Send the frozen account owner's NIP-98 authorization in `Authorization` and the replacement transport key's NIP-98 authorization in `X-CAS-Transport-Authorization`. Both signatures commit to the same URL, method, and exact body. The inbox consumes the owner challenge once and independently checks the replacement lock, mint, and approved relays. A spent payment, a recent user retry, or a delivery lease already in progress prevents a new schedule. The two actions share a ten-minute cooldown.

The encrypted override affects delivery for that payment only. The original request ID, proof set, mint, owner, and financial route remain bound to the payment. The worker invalidates an earlier in-flight observation, checks the mint again, and wraps only original unspent proofs for the verified destination. Subsequent retries use that destination. A prior gift already accepted by a relay may still arrive at the old inbox. Both gifts remain locked to the same spending key.

The override is part of the CAS database backup. A restore from before an override can lose the latest delivery preference even when the payment remains financially recoverable from the independent journal. Before resuming delivery writers from a stale restore, reconcile known transport changes against newer database evidence or have the owner authorize the destination again. Keep these details in protected recovery evidence.
