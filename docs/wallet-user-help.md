# Lightning Goats Wallet help

Open the [Lightning Goats Wallet](https://wallet.lightning-goats.com/).
Use your Nostr signer to choose the account that owns your Lightning address.
Use the wallet passphrase to unlock the funds stored in this browser. Your
Nostr account can authorize address settings and the CAS inbox. The encrypted
wallet backup is what you need to carry the spending key and saved funds to a
different browser.

## Start, lock, or restore

Open the wallet while online. If you see **Encrypted wallet unavailable**
after starting offline, reconnect and reload the same browser profile. Keep
your site data intact. Clearing it can erase the wallet stored on this device.

The pilot is limited to its enrolled account. Expand **Wallet Nostr account**
to see the public key this wallet expects. Choose the matching account in
your signer.

If an invitation build offers **Connect browser signer**, select the account in
your extension first. For a new wallet, enter a passphrase of at least 16
characters twice and choose **Create wallet**. If you
already have funds in another browser, restore your checkpoint instead.
**Switch Nostr account** opens a separate wallet for the selected account.
Switch back to see your original balance and Activity.

- **Browser extension** — Enter your wallet passphrase, choose **Unlock
  wallet**, and approve the request in your extension.
- **Phone signer** — Open the wallet on a separate screen. Choose **Connect
  a phone signer** and scan the private QR with a Nostr Connect (NIP-46)
  signer on your phone within two minutes. Approve the connection. After
  **Phone connected** appears, enter your wallet passphrase in the wallet
  and choose **Unlock wallet**. Approve the wallet and inbox requests on
  your phone. Keep the pairing QR private.

Locking or reloading ends the phone connection. Pair again with a fresh QR
to reopen the wallet. If the wrong account was selected, choose the matching
account on your phone and scan a new code.

Create a wallet when you intend to start a new vault. From an existing wallet,
select **Download encrypted checkpoint** and save its matching **Recovery code**
separately. Download a fresh checkpoint after your balance or pending activity
changes. Lock the wallet when you leave a shared computer.

To verify a backup or move the wallet to another profile, lock the original
wallet and close its tabs. Open [Backup & Restore](https://wallet.lightning-goats.com/?view=restore)
in a fresh browser profile with the same Nostr signer. Choose the encrypted
file, enter the wallet passphrase and matching recovery code, then select
**Restore encrypted wallet**. Choose **Check restored proofs** and compare the
available balance and Activity with your original wallet. Lock the restored
copy before reopening the original.

If your signer opens the wrong Nostr account, cancel and select the correct
identity in the signer before continuing. If it rejects a request, check the
site and account shown in the prompt, then start the action again.

## Activity

**Activity** appears below **Send** and **Receive** when you unlock the
wallet. Select a payment to see its amount, fees and status. If a
Lightning payment is pending, use **Filter pending** to focus on it.
**Show all** returns to the full list. The full list also returns when the
last pending payment resolves.

## Receive

For a one-time payment, choose **Receive → Lightning invoice**, enter the
amount in sats, and select **Create invoice**. The sender can scan the QR or
use **Copy invoice**. Keep the wallet unlocked to see the payment credit
automatically. If you close the page, unlock the same wallet to resume
checking the saved invoice. Check **Activity** for the credit.

To receive Cashu from a compatible wallet, choose **Receive request QR** in
the Receive drawer or use **Copy receive request**. You can also import a
Cashu token in the same drawer.

### Reusable Lightning address

In the pilot, share the address you already enrolled. New registration
is closed. For a one-time Lightning QR use **Receive → Lightning invoice**.
**Receive request QR** is for Cashu.

When registration is enabled, choose **Receive → Load or set up address**.
Review the proposed address and receiving wallet fingerprint. Select
**Confirm and sign address** to bind this wallet’s reusable request.
The public payment page and Nostr lookup stay off. Wait for **Linked to
this wallet** before using **Copy Lightning Address**. If the address
belongs to a different wallet, check the original wallet before sharing.

Your Lightning address can receive repeat payments while the browser is
closed. The sender pays a Lightning invoice. The mint issues locked ecash
for the wallet that was bound to the address when the invoice was opened.
The wallet can then redeem it with the matching spending key. The net credit
may be smaller than the Lightning payment after mint fees.

For new ordinary Lightning payments in the pilot, keep the wallet unlocked.
Look for **Signed inbox sync is active** and check **Activity** for the credit.
When you return after several payments, leave the wallet open while it checks
receipts one at a time. A temporarily unavailable receipt may take a minute
or more to reappear. If the sender has paid, avoid requesting a second payment.

For a missed payment, older receipt, or zap, open **Settings** using the gear
at the top of the wallet. Under **Incoming Lightning payments**, choose
**Find issued receipts**, then **Claim issued receipt**.
The signed [CAS inbox](https://lightning-goats.com/cas/inbox) also lets you
export unspent ecash for recovery. In **Receive**, paste the export into
**Cashu token** and select **Import Cashu token**. Keep the export private. Repeating an
already redeemed export adds zero sats.

If a payment is waiting for settlement or issuance, keep the sending wallet's
confirmation private and check the same inbox entry again. If an import is
pending, open the original wallet and use **Recover pending Cashu import**. Its
encrypted local state records the mint operation needed for recovery.

## Send and follow up

Use **Send** to enter a supported Lightning address or BOLT11 invoice. You
can also use **Scan QR** for a Lightning invoice, Lightning address, compatible
locked Cashu request, or Cashu token. Choose a QR image or paste the details if
you cannot use the camera. A scan opens the corresponding review, amount, or
import screen. Review the destination, amount, and fee or fee reserve before
confirming. Share bearer tokens privately. Anyone holding a bearer token can
redeem it. Copy the token if it exceeds the size of one QR code.

### Send a Cashu token

Choose **Send → Ecash**. Leave **Direct Cashu** off, enter the amount,
and choose **Review Cashu send**. Check the amount and mint fee. Choose
**Create Cashu token** once. Show **Token QR** to the recipient privately or
use **Copy Cashu token** to share it through a private channel.

**Token prepared** in Activity means the amount has left your available
balance. Ask the recipient to confirm they received it. If you closed the
screen before sharing, go back to **Send → Ecash**, choose the original
entry under **Saved Cashu tokens** and select **Open saved token**.
Creating another token spends more sats.

### Direct Cashu and pending payments

If the mint refuses a Lightning payment to another address on the same mint
and that recipient has opted in to Direct Cashu, the wallet offers **Use Direct
Cashu**. Choose it to review the same address and amount as a Cashu transfer.
Confirm once to send. If the relay cannot confirm delivery, reopen the saved
Direct Cashu transfer and choose **Deliver saved transfer**. This retries the
saved delivery.

If a Lightning payment stays pending, leave the wallet unlocked and online.
It checks the original payment automatically and recovers any change. If you
locked or closed the wallet, reopen the same profile and unlock it to resume
checks. The wallet holds the funds while the outcome is uncertain.

You can also select **Check pending Lightning payment** in Activity.
Retry only if the wallet offers that option for the saved payment. Paying
a replacement invoice can pay the recipient twice.

For a pending Cashu send, use **Check pending Cashu send** or retry delivery
of the saved transfer if offered.

## Recover on another device

Lock the original wallet and close its other tabs. Open the wallet in a fresh
browser profile with the original Nostr account. Restore the encrypted backup
and enter its passphrase and matching recovery code. Resolve any saved pending
operation, then use **Check restored proofs** before spending. A backup can omit payments or change that
arrived after it was created. Keep the original browser data if you need to
return to the more recent vault. Use only one active copy when spending.

## Ask for help

Use the [Lightning Goats contact page](https://lightning-goats.com/#contact)
to request private help. Share the action, the general status or error, the
device and browser, and whether the issue followed a reload or restore. Keep
your wallet passphrase, Nostr private key, backup and recovery code, invoices,
proofs and tokens out of support messages and public issue reports. Support can
guide you through recovery while you enter those details in your own wallet.
