# Private payment inbox

The native `inbox` command binds `CAS_INBOX_ENDPOINT` in a restricted
directory. The edge enables its four POST routes only when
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

Retry schedules a fresh proof observation for the original transport. It
cannot create a new payment, bypass the proof check or change the spending key.
Retries are rate-limited per payment. Verified transport replacement and
portable encrypted file export are future recovery interfaces.
