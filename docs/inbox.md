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
Retries are rate-limited per payment.

## Retaining recipient-locked proofs

Leave `CAS_INBOX_RETAINED_V1` unset for the default behavior above. Set it
to `yes` on the private inbox only when the wallet can store, recover and
spend the original P2PK proofs. Retaining the proofs avoids an immediate
exchange fee. The mint can link the original proofs to a later spend, and
that spend may incur fees. The sender's Lightning fee is separate.

In this mode, include `"custody":"p2pk-v1"` in **every** signed list and
export body and every automatic poll and export body. Include the field
before signing. Challenge and session creation stay unchanged. A request
without the field returns 403 after authentication. Upgrade the client
before continuing. An unsupported mode returns 400. Retry and retarget
actions are unavailable.

An export returns the token and its current unspent value in `sats`. The
additional `receipt` object binds `operation`, `custody`, `gross_sats` and
`spent_sats`. Check the operation and require
`gross_sats = sats + spent_sats`. A fully unspent 2-sat receipt has
`sats = 2` and `spent_sats = 0`. Spent value is not a fee estimate.
Any pending input or no remaining unspent value returns 409 with no token.
Unavailable proof status or inconsistent amounts return 503.

Reopening a session or exporting again can return the same proofs. Deduplicate
by operation and proof before crediting the wallet, including across relay
and inbox delivery. Confirm durable wallet storage independently of export.
Reconcile outstanding exports and back up the wallet before enabling this
mode. After conversion, recovery must support the new wallet format.

## Fixed-pilot automatic fallback

Apply migration 0028 before enabling `CAS_INBOX_AUTOMATIC_ENABLED=yes` on
both the web edge and inbox worker. The worker requires the exact
`CAS_FIXED_FREE_OWNER`, `CAS_FIXED_FREE_ALIAS` and
`CAS_DELIVERY_NEW_SINCE_UNIX` used by the fenced delivery worker. The edge
uses `CAS_INBOX_UPSTREAM` and the existing `CAS_WALLET_API_ORIGIN` browser
policy. The four routes share a separate ingress bucket of 24 requests
per minute per source. Allow at least ten seconds between routine polls
and back off on HTTP 429 or a failed cross-origin fetch.

| POST under `/api/v1/inbox/automatic` | Request | Response |
| --- | --- | --- |
| `/challenge` | Empty body or `{}` | `{"sign_url":"…"}` |
| `/session` | NIP-98 authorization for the returned URL and the exact `{}` body | `{"token":"…","expires_in":600}` |
| `/poll` | Bearer token and `{}` or `{"before":"<UUID>"}` | `{"operations":["<UUID>"],"next_before":null,"expires_in":600}` (up to 50 operation IDs, with a UUID cursor when more are available) |
| `/export` | Bearer token and `{"operation":"<UUID>"}` | `{"token":"<Cashu token>","sats":2}` |

The session token is a 43-character base64url value. Keep it only in
unlocked browser memory and clear it on lock. A successful poll renews the
ten-minute idle deadline up to eight hours from session creation. Use the
returned `expires_in` (whole seconds remaining) to update the browser
deadline. Exports do not extend the session. The inbox holds at most 32
session digests in memory and forgets them on restart. At expiry or HTTP 401,
discard the token and report that a fresh signed session is required.
An out-of-scope export returns 404. An in-scope
export with zero confirmed unspent proofs returns 409.

The wallet keeps the unprocessed operation IDs from at most one page in
unlocked memory. Each 11-second turn starts up to two signed-session
requests, including the poll. A rate limit or failed cross-origin request
delays the next turn by 22 seconds. Resume at the interrupted ID. Treat
404 and 409 as deferrals for this pass, then reconsider them on a later
pass. Follow only the returned cursor after finishing the page. A slow
delivery observer can leave many spent rows in the listing. Restarting
from the top after each throttle can hide older receipts indefinitely.

Queued IDs confer no spending authority. Each export still requires the
live session, the original proof-state check and the wallet's normal
import checks. Pending work and restore checks take priority. Locking
stops polling and drops the page. Reopening requires fresh authorization.
Expired or denied sessions stop with a notice. A backlog can require a
further signed session. This leaves the server limits and manual recovery
paths intact. Run `npm --prefix wallet test` for the two-page regression.

Polling and export are limited to original, paid, issued ordinary Lightning
admissions at or after the inclusive cutoff. For the existing single-owner pilot, use the
signed manual inbox for older payments, reconstructed admissions and zaps.
The invitation rehearsal has a stricter guest policy described below. Export checks the
original proofs at the pinned mint and returns only confirmed unspent
proofs. Relay and fallback delivery may overlap. The wallet reconciles both
against the same proof set.

## Guest recovery gate for an invitation build

These are required outcomes for a paid, issued payment with the original
wallet route. They describe the guest account only. Keep the incumbent's
signed historical recovery policy intact. Automatic access also requires a
valid session. Every manual read requires a fresh authorized signature.

| Guest receipt | Signed manual list and export | Automatic |
| --- | --- | --- |
| Original ordinary payment at or after cutoff | Eligible | Eligible |
| Original zap at or after cutoff | Eligible | Denied |
| Reconstructed payment with independently authenticated original admission at or after cutoff | Eligible | Denied |
| Missing, contradictory or pre-cutoff evidence, or a different owner or route | Denied | Denied |

The schema 28 invitation rehearsal failed the second and third manual cases.
Keep the invitation closed until a tested release proves both. An eligible
row still requires proof-state checks before export. Do not infer eligibility
from the existence of an invoice, settlement time, restore time, operation
identifier, the restore-only flag or the matching account alone.

A release must specify its authenticated admission record and verifier.
Bind the original operation, domain, owner, alias, route version and original
admission time to the journaled payment. Protect the record and verification
material for the full recovery lifetime of the obligation. During isolated
reconciliation verify provenance, route and cutoff against the historical
assignment, reject tampering and conflicting imports, and prove duplicate
import is idempotent. Keep unsupported evidence on hold for reconciliation.
See [recovery eligibility](disaster-recovery.md#preserve-delivery-eligibility).

## Portable encrypted backup

1. In the private inbox, export a payment and select **Download encrypted file**.
2. Save the `.casecash` file and its generated recovery code separately. Each
   download generates a different code. Keep your wallet seed or imported
   P2PK spending key in its own backup.
3. On the replacement device, restore the original spending key in a compatible
   wallet. Open `/cas/recovery`, select the file, enter its code, and copy the
   recovered Cashu token into the wallet. The page opens the file locally once
   loaded, and redemption requires the mint.
4. Clear the recovery details and any sensitive clipboard contents after import.
   The mint determines whether the proofs are still spendable at redemption.

If the website is unavailable, use `open-export.mjs` from a trusted copy of
the release with Node.js 24. Run these commands in Bash from a private directory
with the encrypted file and the opener. The prompt reads the code without
echoing it, and the opener creates a new mode-0600 file for importing.

```bash
IFS= read -r -s -p 'Recovery code: ' cas_recovery_code
printf '\n'
printf '%s\n' "$cas_recovery_code" | node ./open-export.mjs ./cashu-recovery.casecash ./restored.cashu
unset cas_recovery_code
```

Delete the plaintext file when you finish importing it. The file and its code
back up the proof data. Redemption still requires the original spending key.

The version 1 format contains the eight ASCII bytes `CASREC1\n` (ending in
a line feed), a random 12-byte nonce, the AES-256-GCM ciphertext, and a 16-byte
authentication tag. The first 20 bytes are authenticated as additional data.
The plaintext is the exact UTF-8 Cashu V3 token, limited to 256 KiB. The
`casrk1_` prefix is followed by the 32 random key bytes encoded as canonical,
unpadded base64url. The browser generates the key and encrypts locally.

## Verified transport recovery

Enable `CAS_INBOX_RETARGET_ENABLED=yes` only after staging. Configure the same `CAS_APPROVED_RELAYS` on the inbox and delivery workers. The owner can select **Send to a new inbox** for an issued payment and paste a reusable **Receive Locked Ecash** request from the recovered wallet. The recovered wallet must use the original P2PK spending key. Its Nostr receiving identity needs access to a compatible signer. If that identity cannot sign, the owner can still export the locked proofs and import them with the original spending key.

Request a challenge with `{"action":"retarget"}`. POST `{ "operation": "...", "wallet_request": "..." }` to the canonical challenge URL. Send the frozen account owner's NIP-98 authorization in `Authorization` and the replacement transport key's NIP-98 authorization in `X-CAS-Transport-Authorization`. Both signatures commit to the same URL, method, and exact body. The inbox consumes the owner challenge once and independently checks the replacement lock, mint, and approved relays. A spent payment, a recent user retry, or a delivery lease already in progress prevents a new schedule. The two actions share a ten-minute cooldown.

The encrypted override affects delivery for that payment only. The original request ID, proof set, mint, owner, and financial route remain bound to the payment. The worker invalidates an earlier in-flight observation, checks the mint again, and wraps only original unspent proofs for the verified destination. Subsequent retries use that destination. A prior gift already accepted by a relay may still arrive at the old inbox. Both gifts remain locked to the same spending key.

The override is part of the CAS database backup. A restore from before an override can lose the latest delivery preference even when the payment remains financially recoverable from the independent journal. Before resuming delivery writers from a stale restore, reconcile known transport changes against newer database evidence or have the owner authorize the destination again. Keep these details in protected recovery evidence.
