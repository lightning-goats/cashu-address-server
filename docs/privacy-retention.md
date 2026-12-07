# Privacy and data retention

This describes the CAS application and its deployment templates. The operator
must publish the deployment's support contact, data retention periods, and
service providers before opening public enrollment.

## What CAS handles

| Data | Collection and disclosure |
| --- | --- |
| Account and wallet route | CAS stores the Nostr public key, address, and versioned receiving route. The route is encrypted at rest. Publishing a payment page can disclose profile fields, the reusable direct request, or separately approved NIP-61 receiving details. A disclosed request can include the public spending lock, receiving identity, and relay hints. |
| Payments and recovery | The application stores the destination, amount, invoice and payment hash, and processing state. Encrypted records hold the information needed to reconcile claims, publish signed receipts, and recover issued proofs. An independent encrypted journal keeps original claim details needed after host loss. |
| Sign-in and DNS verification | CAS stores a challenge digest and expiry. Signing challenges expire after two minutes and can be used once. Pending Organization DNS claims expire after 24 hours. The DNS TXT value is visible through the registrant's DNS provider while published. |
| Private delivery | CAS sends encrypted NIP-17 gift wraps through the configured relays. Relays can observe submission times, network connections, and delivery routing tags. A relay acknowledgment records acceptance. The receiving wallet and mint provide the evidence of redemption. |
| Public zaps | A paid NIP-57 zap can publish a signed receipt with the invoice, zap request, and relevant public tags. A zap request can include a payer's public identity and message. Relays and readers can retain copies. |
| Optional account features | Merchant checkout records contain order terms and payment references. Organization and Creator features store membership and authorization history, settlement records, and configured receiver details. Creator webhook recipients receive settlement time and an opaque event ID, plus the amount when enabled. Public overlay links should be shared only with their intended viewers. |

Private inbox status and export require a fresh signature from the Nostr
identity that owned the payment when it was admitted. The response and site
send no-store and no-referrer headers. The browser opens portable encrypted
backups locally, and the recovery code is kept with the user. Direct Cashu
payments can take place entirely between wallets, with delivery and recovery
handled by those wallets.

## Custody and operator access

The mint and its Lightning backend control invoice settlement, issuance,
availability, and redemption fees. Before issuance, the operator and its
software handle the binding between the paid invoice and the recipient's
locked wallet route. The operator can interrupt service. After correct issuance,
spending the proof set requires the recipient's original P2PK private key.
Keep wallet seeds, imported spending keys, and Nostr Wallet Connect credentials
in your wallet or its authorized client. CAS has no recovery process for a lost
wallet spending key.

If the mint or private link is offline, new invoice creation can stop and
proof export may have to wait for a current mint check. CAS reconciles known
settlements when the link returns. The private inbox can help with relay
retention gaps. Funds in a previously downloaded backup still require the
original key and a reachable mint for redemption. [Wallet recovery](wallet.md#recover-a-payment-or-change-wallets)

## Retention and deletion

- The optional cleanup timer removes expired signing challenges and unverified
  DNS claim rows from the active database at least 24 hours after they expire.
  Cleanup is batched. Large backlogs can lengthen that period. Completed DNS
  verification consumes the pending claim and retains the verified domain
  binding and audit event under the Organization policy.
- Historical addresses and immutable wallet route versions support resolution
  of outstanding payments and prevent reassignment. Recovery and financial
  tables, issued proofs, Organization audit events, merchant history, backups,
  and the independent journal have no automatic age-based deletion in CAS.
  Publish the operator's policies for access, retention, and disposition of
  these records after reviewing settlement and recovery requirements.
- Revoking a public disclosure stops that CAS view from publishing it. Copies
  may remain with relays, search caches, recipients, or backups. Update
  independently published Nostr metadata with the signer that published it.
- Expired authorization, a suspended account, and a removed public profile
  are distinct from deletion of financial history. Use the deployment's
  published contact to request data access, correction, suspension, or
  deletion. The operator should authenticate the requester, identify each
  affected data store, and explain what can be removed and what must be
  retained for reconciliation.

For a payment support request, use the operator's private channel and provide
the operation reference from your inbox and approximate time. Keep wallet
seeds, signing keys, recovery codes, Cashu tokens, authentication headers,
and raw zap requests out of tickets and public issues. Challenge cleanup and
address changes cannot recover a lost spending key.

## Operator review before public enrollment

- Record the entities operating CAS, the mint, the Lightning backend, and any
  merchant and backup integrations. Review applicable jurisdictions and
  business obligations with the operator's qualified advisers. Publish the
  support channel, fees, availability limitations, and user request procedure.
- Review retention periods for the active database, backups and WAL, journal,
  service logs, and any contracted providers. Document who can retrieve
  records, who approves removal, and how a restore handles prior requests.
  Make sure backup rotation preserves the WAL needed by retained base backups.
- Verify scoped database roles, credential access, protected backup storage,
  and the latest isolated restore. Enable expired-challenge cleanup only after
  applying the scoped grants and testing the job on the staging host.
- Check the effective Nginx, PostgreSQL, and service log configuration. The
  supplied Nginx template disables access logging for invoice callbacks and
  signed account routes. Confirm a synthetic signed query and an invoice
  failure leave no credentials, raw requests, or proof exports in retained
  logs. Review any upstream proxy, SQL tracing, and log forwarding separately.
- Explain what third-party relays, webhooks, external signers, wallet clients,
  and payer clients receive. Keep optional disclosure and sharing under
  user control. Record how the deployment handles suspected credential
  compromise and how to pause admission while preserving recovery.

[Native staging](native-staging.md) · [Lost-host recovery](disaster-recovery.md)
