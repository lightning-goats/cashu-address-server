# Lightning Goats Wallet help

Open the [Lightning Goats Wallet](https://wallet.lightning-goats.com/).
Use your Nostr signer to choose the account that owns your Lightning address.
Use the wallet passphrase to unlock the funds stored in this browser. Your
Nostr account can authorize address settings and the CAS inbox. The encrypted
wallet backup is what you need to carry the spending key and saved funds to a
different browser.

## Start, lock, or restore

Create a wallet only when you intend to start a new vault. If you already use
this wallet in a different browser profile or device, choose **Restore backup**
with that wallet's encrypted file and passphrase. Keep the file and passphrase
in separate places. Download a fresh backup after your balance or pending
activity changes. Lock the wallet when you leave a shared computer.

If your signer opens the wrong Nostr account, cancel and select the correct
identity in the signer before continuing. If it rejects a request, check the
site and account shown in the prompt, then start the action again.

## Receive

Your Lightning address can receive repeat payments while the browser is
closed. The sender pays a Lightning invoice. The mint issues locked ecash
for the wallet that was bound to the address when the invoice was opened.
The wallet can then redeem it with the matching spending key. The net credit
may be smaller than the Lightning payment after mint fees.

In the existing pilot, use your signed [CAS inbox](https://lightning-goats.com/cas/inbox)
to open the payment and export unspent ecash. In the wallet, choose **Claim a
payment**, paste the export, and select **Import token**. Keep the export
private. Repeating an already redeemed export does not add to your balance.

If a payment is waiting for settlement or issuance, keep the sending wallet's
confirmation private and check the same inbox entry again. If an import is
pending, open the original wallet and use **Recover pending import**. Its
encrypted local state records the mint operation needed for recovery.

## Send and follow up

When the Send feature is available, review the destination, amount, and fee or
fee reserve before confirming. For a pending outgoing Lightning payment,
reopen the same vault and wait for the wallet to reconcile the mint quote and
change. Creating another invoice can pay twice. For a shareable Cashu token,
send it privately to its intended recipient. Anyone who can read a bearer
token can try to redeem it.

If you restore after the most recent payment, compare the wallet's recovered
activity with your encrypted backup before spending. The mint determines
whether a proof can still be spent. A balance displayed in an old browser or
backup is not a reason to repeat a pending payment.

## Ask for help

Use the [Lightning Goats contact page](https://lightning-goats.com/#contact)
to request private help. Share the action, the general status or error, the
device and browser, and whether the issue followed a reload or restore. Keep
your wallet passphrase, Nostr private key, backup and recovery code, invoices,
proofs and tokens out of support messages and public issue reports. Support can
guide you through recovery while you enter those details in your own wallet.
