import {verifyEvent} from "nostr-tools/pure";
import {createVault, restoreVault, unlockVault, walletExists} from "./vault.js";
import {balance, importToken, newWallet, receiveRequest, reconcileRestored, recoverPending} from "./wallet.js";
import {confirmSpend, recoverSpend, releaseExpiredSpend, reviewSpend, SpendError} from "./spend.js";
import {confirmCashuSend, readCashuHandoff, recoverCashuSend, reviewCashuSend} from "./cashu-send.js";
import {resolveLightningAddress} from "./lightning-address.js";

const node = id => document.getElementById(id);
const controls = [...document.querySelectorAll("button, select, #spend-quiescent")];
let session;
let spendReview;
let spendRelease;
let sendReview;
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
        for (const id of ["invoice", "address", "address-amount", "send-amount", "handoff-token"]) node(id).value = "";
        spendReview = undefined;
        spendRelease = undefined;
        sendReview = undefined;
        return;
    }
    const {box, state} = await session.read();
    const melt = state.pending?.kind === "melt";
    const send = state.pending?.kind === "send";
    const inputs = melt ? state.pending.payload.inputs : send ? state.pending.inputs : [];
    const reserved = inputs.reduce((total, proof) => total + proof.amount, 0);
    const blocked = Boolean(state.pending || state.restoreCheck);
    node("balance").textContent = state.restoreCheck ? "0" : (balance(state) - reserved).toString();
    node("request").value = receiveRequest(state, config);
    node("claim").hidden = blocked;
    node("pending").hidden = !state.pending || melt || send;
    node("spend-form").hidden = blocked;
    node("spend-pending").hidden = !melt;
    node("spend-retry").hidden = true;
    node("spend-quiescent").checked = false;
    node("spend-release-options").open = false;
    spendRelease = melt ? {vaultId:box.id, revision:box.revision, quote:state.pending.quote.quote} : undefined;
    node("restore-proof-check").hidden = !state.restoreCheck;
    node("check-restored-proofs").hidden = Boolean(state.pending);
    node("cashu-send-form").hidden = blocked;
    node("send-pending").hidden = !send;
    node("send-retry").hidden = true;
    if (blocked) {
        spendReview = undefined;
        sendReview = undefined;
    }
    if (melt) {
        node("pending-spend-amount").textContent = state.pending.quote.amount;
        node("pending-spend-maximum").textContent =
            state.pending.quote.amount + state.pending.quote.fee_reserve + state.pending.inputFee;
    }
    node("handoff-list").replaceChildren(...(state.outbox ?? []).map((item,index) =>
        new Option(`Send ${index+1} · ${item.amount} sats`,item.id)));
    node("cashu-handoffs").hidden = Boolean(state.restoreCheck || !state.outbox?.length);
    node("handoff-token").value = "";
    node("handoff-result").hidden = true;
    showSpendReview();
    showSendReview();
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
    notice("Backup restored. Resolve any pending operation and check the restored proofs.");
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
    node("address-form").hidden = Boolean(spendReview || node("spend-form").hidden);
    node("spend-address-review").hidden = !spendReview?.address;
    if (!spendReview) return;
    if (spendReview.address) {
        node("spend-address-review").textContent = spendReview.address + " · " + spendReview.description;
    }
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

node("address-form").onsubmit = event => {
    event.preventDefault();
    if (spendReview) return;
    action(async () => {
        const payee = await resolveLightningAddress(node("address").value, node("address-amount").valueAsNumber);
        spendReview = {...await reviewSpend(session, config, payee.invoice),
            address:payee.address, description:payee.description};
        node("invoice").value = payee.invoice;
        showSpendReview();
        notice("Review the Lightning Address, amount and fees before paying.");
    });
};

node("cancel-payment").onclick = () => {
    if (spendReview?.address) node("invoice").value = "";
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

node("spend-release").onclick = () => action(async () => {
    if (!spendRelease || !node("spend-quiescent").checked) {
        notice("Confirm all other wallet copies and payment retries have stopped.");
        return;
    }
    const result = await releaseExpiredSpend(session, config, {...spendRelease, quiescent:true});
    await render();
    if (result.kind === "released") notice("Expired payment cleared. Its proofs remain in the wallet.");
    else if (result.kind === "expiry-unverified") {
        notice("The mint did not confirm expiry for this exact unpaid quote. Proofs remain reserved.");
    } else notice("The release checks did not pass. Proofs remain reserved.");
});

node("check-restored-proofs").onclick = () => action(async () => {
    const result = await reconcileRestored(session, config);
    await render();
    if (result.kind === "pending-proofs") notice("Some restored proofs are still pending. Check again once their state is known.");
    else if (result.kind === "pending-operation") notice("Resolve the saved operation before checking the restored proofs.");
    else notice(`Restored proofs checked. Removed ${result.spent} spent proof(s).`);
});

function showSendReview() {
    node("send-review").hidden = !sendReview;
    node("send-amount").readOnly = Boolean(sendReview);
    node("review-send").hidden = Boolean(sendReview);
    if (!sendReview) return;
    node("send-review-amount").textContent = sendReview.pending.amount;
    node("send-review-fee").textContent = sendReview.pending.fees;
}

function showSendResult(result) {
    if (result.kind === "ready") {
        node("handoff-list").value = result.id;
        notice("Bearer token saved. Show it when you are ready to share it.");
    } else if (result.kind === "retry") {
        node("send-retry").hidden = false;
        notice("The mint reports the original send inputs unspent. You can retry the saved send.");
    } else if (result.kind === "empty") {
        notice("No pending Cashu send.");
    } else {
        notice("Cashu send pending. Check the saved send before starting another.");
    }
}

node("cashu-send-form").onsubmit = event => {
    event.preventDefault();
    if (sendReview) return;
    action(async () => {
        sendReview = await reviewCashuSend(session,config,node("send-amount").valueAsNumber);
        showSendReview();
        notice("Review the bearer token amount and mint fee before creating it.");
    });
};

node("cancel-send").onclick = () => {
    sendReview = undefined;
    showSendReview();
};

node("confirm-send").onclick = () => {
    if (!sendReview) return;
    action(async () => {
        const reviewed = sendReview;
        sendReview = undefined;
        showSendReview();
        const result = await confirmCashuSend(session,config,reviewed);
        node("send-amount").value = "";
        await render();
        showSendResult(result);
    });
};

for (const [button,retry] of [["send-check",false],["send-retry",true]]) {
    node(button).onclick = () => action(async () => {
        const result = await recoverCashuSend(session,config,retry);
        await render();
        showSendResult(result);
    });
}

node("handoff-list").onchange = () => {
    node("handoff-token").value = "";
    node("handoff-result").hidden = true;
};

node("show-token").onclick = () => action(async () => {
    node("handoff-result").hidden = true;
    node("handoff-token").value = "";
    try {
        node("handoff-token").value = await readCashuHandoff(session,config,node("handoff-list").value);
    } catch {
        throw new PublicError("The saved token could not be confirmed unspent.");
    }
    node("handoff-result").hidden = false;
});

node("copy-token").onclick = () => action(async () => {
    let token;
    try { token = await readCashuHandoff(session,config,node("handoff-list").value); }
    catch {
        node("handoff-list").onchange();
        throw new PublicError("The saved token could not be confirmed unspent.");
    }
    await navigator.clipboard.writeText(token);
    notice("Token copied. Anyone with it can spend it.");
});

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
