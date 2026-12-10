import {verifyEvent} from "nostr-tools/pure";
import {createVault, restoreVault, unlockVault, walletExists} from "./vault.js";
import {balance, importToken, newWallet, receiveRequest, recoverPending} from "./wallet.js";
import {confirmSpend, recoverSpend, reviewSpend, SpendError} from "./spend.js";

const node = id => document.getElementById(id);
const controls = [...document.querySelectorAll("button")];
let session;
let spendReview;
let busy = false;
const notice = value => { node("status").textContent = value; };

async function loadRuntimeConfig(base) {
    if (location.origin !== base.origin || !window.isSecureContext) throw new Error();
    const response = await fetch("/wallet-config.json", {
        cache: "no-store", mode: "same-origin", redirect: "error",
    });
    if (!response.ok || response.headers.get("content-type")?.split(";")[0] !== "application/json") {
        throw new Error();
    }
    const {owner, relay} = await response.json();
    if (typeof owner !== "string" || !/^[a-f0-9]{64}$/.test(owner) || typeof relay !== "string") {
        throw new Error();
    }
    const url = new URL(relay);
    if (url.protocol !== "wss:" || !url.hostname || url.username || url.password || url.hash || url.search || url.port) {
        throw new Error();
    }
    return {...base, owner, relay: url.href};
}

const config = __WALLET_RUNTIME_CONFIG__
    ? await loadRuntimeConfig(__WALLET_CONFIG__).catch(() => null)
    : __WALLET_CONFIG__;
if (!config) {
    notice("The wallet configuration is unavailable. Contact the operator.");
    throw new Error("Wallet configuration unavailable");
}

async function authorizeOwner() {
    if (location.origin !== config.origin || !window.isSecureContext) throw new Error("Open the approved wallet origin.");
    const signer = window.nostr;
    if (!signer || await signer.getPublicKey() !== config.owner) {
        throw new Error("Select the approved owner in your NIP-07 signer.");
    }
    const unsigned = {
        kind: 27235, created_at: Math.floor(Date.now() / 1000), content: "",
        tags: [["u", config.origin + "/"], ["method", "GET"], ["challenge", crypto.randomUUID()]],
    };
    const event = structuredClone(await signer.signEvent(unsigned));
    if (event?.pubkey !== config.owner || event.kind !== unsigned.kind || event.content !== "" ||
        event.created_at !== unsigned.created_at || JSON.stringify(event.tags) !== JSON.stringify(unsigned.tags) ||
        !verifyEvent(event)) throw new Error("The owner signature did not match this wallet.");
}

async function render() {
    if (!session) {
        node("access").hidden = false;
        node("wallet").hidden = true;
        const exists = await walletExists();
        node("open").textContent = exists ? "Unlock wallet" : "Create wallet";
        node("new-help").hidden = exists;
        node("restore").hidden = exists;
        node("request").value = "";
        node("token").value = "";
        node("passphrase").value = "";
        node("invoice").value = "";
        spendReview = undefined;
        return;
    }
    const {state} = await session.read();
    const melt = state.pending?.kind === "melt";
    const reserved = melt ? state.pending.payload.inputs.reduce((total, proof) => total + proof.amount, 0) : 0;
    node("balance").textContent = (balance(state) - reserved).toString();
    node("request").value = receiveRequest(state, config);
    node("claim").hidden = Boolean(state.pending);
    node("pending").hidden = !state.pending || melt;
    node("spend-form").hidden = Boolean(state.pending);
    node("spend-pending").hidden = !melt;
    node("spend-retry").hidden = true;
    if (melt) {
        spendReview = undefined;
        node("pending-spend-amount").textContent = state.pending.quote.amount;
        node("pending-spend-maximum").textContent =
            state.pending.quote.amount + state.pending.quote.fee_reserve + state.pending.inputFee;
    }
    showSpendReview();
    node("access").hidden = true;
    node("wallet").hidden = false;
}

async function action(run) {
    if (busy) return;
    busy = true;
    controls.forEach(control => { control.disabled = true; });
    try {
        await run();
    } catch (error) {
        // Errors from wallet libraries and untrusted mint responses can contain
        // payment material. Show only controlled, generic UI messages.
        notice((error instanceof PublicError || error instanceof SpendError) ? error.message : "The wallet action could not be completed. Check the wallet state before retrying.");
    } finally {
        busy = false;
        controls.forEach(control => { control.disabled = false; });
    }
}
class PublicError extends Error {}

async function ensureOwner() {
    try { await authorizeOwner(); }
    catch { throw new PublicError("Approve the wallet with the configured NIP-07 owner to continue."); }
}

function takePassphrase() {
    const passphrase = node("passphrase").value;
    node("passphrase").value = "";
    if (!passphrase) throw new PublicError("Enter your wallet passphrase.");
    return passphrase;
}

node("cas-setup").href = config.cas + "/cas/setup";
node("cas-inbox").href = config.cas + "/cas/inbox";

node("access").onsubmit = event => {
    event.preventDefault();
    action(async () => {
        const passphrase = takePassphrase();
        await ensureOwner();
        const exists = await walletExists();
        if (!exists && passphrase.length < 16) throw new PublicError("Use a passphrase of at least 16 characters.");
        try {
            session = exists ? await unlockVault(config, passphrase) : await createVault(config, passphrase, newWallet());
        } catch { throw new PublicError("The wallet could not be opened. Check the passphrase and browser storage."); }
        await render();
        notice(exists ? "Wallet unlocked." : "Wallet created. Download an encrypted backup.");
    });
};

node("restore-button").onclick = () => action(async () => {
    const passphrase = takePassphrase();
    const file = node("backup-file").files[0];
    node("backup-file").value = "";
    if (!file) throw new PublicError("Choose an encrypted wallet backup.");
    await ensureOwner();
    try { session = await restoreVault(config, passphrase, file); }
    catch { throw new PublicError("Backup could not be restored. Use the correct owner, passphrase and an empty wallet profile."); }
    await render();
    notice("Backup restored. Check the balance and resolve any pending operation.");
});

node("lock").onclick = () => action(async () => {
    session = undefined;
    await render();
    notice("Wallet locked.");
});

node("copy").onclick = () => action(async () => {
    await navigator.clipboard.writeText(node("request").value);
    notice("Receive request copied. Paste it into CAS setup.");
});

function importMessage(result) {
    if (result.kind === "credited") return `Credited ${result.sats} sats.`;
    if (result.kind === "duplicate") return "Already imported. Added 0 sats.";
    if (result.kind === "empty") return "No pending import.";
    return "Import pending. Recover it before trying another token.";
}

node("claim").onsubmit = event => {
    event.preventDefault();
    action(async () => {
        const token = node("token").value;
        node("token").value = "";
        let result;
        try { result = await importToken(session, config, token); }
        catch { throw new PublicError("Import refused. Check the token, wallet and mint before retrying."); }
        await render();
        notice(importMessage(result));
    });
};

node("recover").onclick = () => action(async () => {
    const result = await recoverPending(session, config);
    await render();
    notice(importMessage(result));
});

function showSpendReview() {
    node("spend-review").hidden = !spendReview;
    node("invoice").readOnly = Boolean(spendReview);
    node("review-payment").hidden = Boolean(spendReview);
    if (!spendReview) return;
    node("spend-amount").textContent = spendReview.quote.amount;
    node("spend-reserve").textContent = spendReview.quote.fee_reserve;
    node("spend-input-fee").textContent = spendReview.inputFee;
    node("spend-maximum").textContent = spendReview.maximum;
}

node("spend-form").onsubmit = event => {
    event.preventDefault();
    if (spendReview) return;
    action(async () => {
        spendReview = await reviewSpend(session, config, node("invoice").value);
        showSpendReview();
        notice("Review the amount and fees before paying.");
    });
};

node("cancel-payment").onclick = () => {
    spendReview = undefined;
    showSpendReview();
};

function showSpendResult(result) {
    if (result.kind === "paid") {
        notice(`Paid ${result.amount} sats. Lightning fee ${result.networkFee} sats. Mint input fee ${result.inputFee} sats.`);
    } else if (result.kind === "retry") {
        node("spend-retry").hidden = false;
        notice("The mint reports this payment unpaid. You can retry the saved payment.");
    } else if (result.kind === "empty") {
        notice("No pending Lightning payment.");
    } else {
        notice("Lightning payment pending. Check this payment before trying another.");
    }
}

node("confirm-payment").onclick = () => {
    if (!spendReview) return;
    action(async () => {
        const reviewed = spendReview;
        spendReview = undefined;
        showSpendReview();
        const result = await confirmSpend(session, config, reviewed);
        node("invoice").value = "";
        await render();
        showSpendResult(result);
    });
};
for (const [button, retry] of [["spend-check", false], ["spend-retry", true]]) {
    node(button).onclick = () => action(async () => {
        const result = await recoverSpend(session, config, retry);
        await render();
        showSpendResult(result);
    });
}

node("download").onclick = () => action(async () => {
    const {box} = await session.read();
    const url = URL.createObjectURL(new Blob([JSON.stringify(box)], {type:"application/json"}));
    const link = document.createElement("a");
    link.href = url;
    link.download = "cas-wallet.caswallet";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    notice("Encrypted backup downloaded.");
});

render().catch(() => notice("Wallet storage is unavailable in this browser."));
