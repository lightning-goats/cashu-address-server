import {verifyEvent} from "nostr-tools/pure";
import {npubEncode} from "nostr-tools/nip19";
import {casClient, CasError} from "./cas.js";
import {drawQr, readQr} from "./qr.js";
import {createVault, restoreVault, unlockVault, walletExists} from "./vault.js";
import {balance, importToken, newWallet, receiveFingerprint, receiveRequest, recoverPending} from "./wallet.js";
import {confirmSpend, recoverSpend, reviewSpend, SpendError} from "./spend.js";

const node = id => document.getElementById(id);
const controls = [...document.querySelectorAll("button")];
let session;
let spendReview;
let busy = false;
let enrollmentRequest;
let address;
let nextPayment;
let activityLimit = 10;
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

const baseConfig = __WALLET_RUNTIME_CONFIG__
    ? await loadRuntimeConfig(__WALLET_CONFIG__).catch(() => null)
    : __WALLET_CONFIG__;
if (!baseConfig) {
    notice("The wallet configuration is unavailable. Contact the operator.");
    throw new Error("Wallet configuration unavailable");
}
let config = baseConfig.multipleAccounts ? {...baseConfig, owner: undefined} : baseConfig;
let cas = config.casReceive ? casClient(config) : undefined;
node("wallet-account").hidden = false;
node("select-owner").hidden = !baseConfig.multipleAccounts;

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
    node("active-owner").textContent = config.owner
        ? npubEncode(config.owner) : "Choose an account in your browser signer.";
    if (!session) {
        node("access").hidden = true;
        node("wallet").hidden = true;
        const exists = config.owner ? await walletExists(config) : false;
        node("open").textContent = exists ? "Unlock wallet" : "Create wallet";
        node("new-help").hidden = exists;
        node("restore").hidden = exists;
        node("request").value = "";
        clearReceiveQr();
        node("token").value = "";
        node("passphrase").value = "";
        resetAddress();
        activityLimit = 10;
        node("activity-list").replaceChildren();
        node("invoice").value = "";
        spendReview = undefined;
        node("access").hidden = !config.owner;
        return;
    }
    const {state} = await session.read();
    const melt = state.pending?.kind === "melt";
    const reserved = melt ? state.pending.payload.inputs.reduce((total, proof) => total + proof.amount, 0) : 0;
    node("balance").textContent = (balance(state) - reserved).toString();
    const pendingBalance = node("pending-balance");
    pendingBalance.hidden = !state.pending;
    if (state.pending) {
        pendingBalance.textContent = melt
            ? `Outgoing payment pending · ${reserved} sats reserved`
            : `Incoming claim pending · ${state.pending.amount} sats expected`;
    }
    renderActivity(state.activity ?? []);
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

function renderActivity(entries) {
    const rows = entries.slice(-activityLimit).reverse().map(entry => {
        const row = document.createElement("li");
        const label = document.createElement("strong");
        label.textContent = `${entry.direction === "sent" ? "Sent" : "Received"} ${entry.amount} sats`;
        const detail = document.createElement("span");
        detail.textContent = `${entry.type === "lightning" ? "Lightning" : "Cashu"} · ${entry.fee} sats fee`;
        const time = document.createElement("time");
        const date = new Date(entry.at);
        time.dateTime = date.toISOString();
        time.textContent = date.toLocaleString();
        row.append(label, detail, time);
        return row;
    });
    node("activity-list").replaceChildren(...rows);
    node("activity-empty").hidden = rows.length !== 0;
    node("show-earlier-activity").hidden = entries.length <= activityLimit;
}

node("show-earlier-activity").onclick = () => action(async () => {
    activityLimit += 10;
    await render();
});

async function action(run) {
    if (busy) return;
    busy = true;
    controls.forEach(control => { control.disabled = true; });
    try {
        await run();
    } catch (error) {
        // Errors from wallet libraries and untrusted mint responses can contain
        // payment material. Show only controlled, generic UI messages.
        const userError = error instanceof PublicError || error instanceof CasError || error instanceof SpendError;
        notice(userError ? error.message : "The wallet action could not be completed. Check the wallet state before retrying.");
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
node("address-service").hidden = !cas;
node("address-inbox").hidden = !cas;

node("select-owner").onclick = () => action(async () => {
    const signer = window.nostr;
    if (!signer) throw new PublicError("Open a Nostr browser signer, select the desired account, and try again.");
    let owner;
    try { owner = await signer.getPublicKey(); }
    catch { throw new PublicError("The signer did not share an account. Approve the account request and try again."); }
    if (!/^[a-f0-9]{64}$/.test(owner)) throw new PublicError("The signer returned an invalid Nostr public key.");
    session = undefined;
    config = {...baseConfig, owner};
    cas = config.casReceive ? casClient(config) : undefined;
    await render();
    notice("Nostr account selected. Use its passphrase to open the wallet.");
    node("passphrase").focus();
});

function resetAddress() {
    enrollmentRequest = undefined;
    nextPayment = undefined;
    showAddress(undefined);
    node("address-review").hidden = true;
    node("address-payments").replaceChildren();
    node("older-payments").hidden = true;
    node("empty-payments").hidden = true;
}

function showAddress(value) {
    address = value;
    node("address-status").textContent = address || "Load your Lightning address with your Nostr signer.";
    node("copy-lightning-address").hidden = !address;
}

function validAddress(value) {
    const domain = new URL(config.cas).hostname;
    return typeof value === "string" && value.endsWith("@" + domain) && /^[a-z0-9-]{1,63}$/.test(value.split("@")[0]) && value.split("@").length === 2;
}

node("load-address").onclick = () => action(async () => {
    enrollmentRequest = undefined;
    node("address-review").hidden = true;
    const settings = await cas.settings();
    if (settings.route_version > 0 && validAddress(settings.address)) {
        showAddress(settings.address);
        return;
    }
    if (settings.address !== null || settings.route_version !== 0) {
        throw new PublicError("The address service returned unexpected settings. Use the signed CAS setup page to check your address.");
    }
    const {state} = await session.read();
    const request = receiveRequest(state, config);
    const {fingerprint} = await cas.preview(request);
    if (fingerprint !== await receiveFingerprint(state)) {
        throw new PublicError("The wallet fingerprint did not match the address service preview.");
    }
    enrollmentRequest = request;
    node("address-status").textContent = "This account has no Lightning address yet.";
    node("wallet-fingerprint").textContent = fingerprint;
    node("address-review").hidden = false;
});

node("save-address").onclick = () => action(async () => {
    const request = enrollmentRequest;
    enrollmentRequest = undefined;
    node("address-review").hidden = true;
    if (!request || request !== receiveRequest((await session.read()).state, config)) {
        throw new PublicError("Load your address again to review the active receiving wallet.");
    }
    const saved = await cas.register(request);
    if (saved.route_version !== 1 || !validAddress(saved.address)) {
        throw new PublicError("The address was not confirmed. Load your address before trying again.");
    }
    showAddress(saved.address);
    notice("Lightning address ready.");
});

node("copy-lightning-address").onclick = () => action(async () => {
    if (address) await navigator.clipboard.writeText(address);
    notice("Lightning address copied.");
});

function paymentLine(payment) {
    const row = document.createElement("li");
    const date = new Date(payment.created_unix * 1000);
    const status = payment.proof_state === "spent" ? "Ecash redeemed"
        : payment.issued ? "Ecash issued"
        : payment.paid ? "Awaiting ecash issuance" : "Awaiting Lightning payment";
    row.append(document.createTextNode(`${payment.amount_msat / 1000} sats · ${status} · ${date.toLocaleString()}`));
    if (payment.issued && !["spent", "pending"].includes(payment.proof_state)) {
        const claim = document.createElement("button");
        claim.type = "button";
        claim.textContent = "Claim payment";
        claim.onclick = () => action(async () => {
            if ((await session.read()).state.pending) throw new PublicError("Recover the pending import before claiming another payment.");
            const {token} = await cas.export(payment.operation);
            const result = await importToken(session, config, token, true);
            await render();
            notice(importMessage(result));
            if (result.kind === "credited" || result.kind === "duplicate") {
                claim.remove();
                row.append(document.createTextNode(" · Claimed"));
            }
        });
        row.append(claim);
    }
    return row;
}

async function loadPayments(before) {
    const page = await cas.list(before);
    if (!Array.isArray(page.payments) || page.payments.some(payment =>
        !/^[0-9a-f-]{36}$/.test(payment?.operation) || !Number.isSafeInteger(payment.amount_msat)
        || !Number.isSafeInteger(payment.created_unix))) {
        throw new PublicError("The address inbox returned an unreadable payment list.");
    }
    const list = node("address-payments");
    if (!before) list.replaceChildren();
    list.append(...page.payments.map(paymentLine));
    node("empty-payments").hidden = list.childElementCount !== 0;
    nextPayment = page.next_before;
    node("older-payments").hidden = !nextPayment;
}

node("load-payments").onclick = () => action(() => loadPayments());
node("older-payments").onclick = () => action(() => loadPayments(nextPayment));

node("access").onsubmit = event => {
    event.preventDefault();
    action(async () => {
        const passphrase = takePassphrase();
        await ensureOwner();
        const exists = await walletExists(config);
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

function clearReceiveQr() {
    const canvas = node("receive-qr");
    canvas.width = canvas.height = 0;
    canvas.hidden = true;
    node("show-receive-qr").textContent = "Show receive QR";
    node("show-receive-qr").setAttribute("aria-expanded", "false");
}

node("show-receive-qr").onclick = () => action(async () => {
    const canvas = node("receive-qr");
    if (!canvas.hidden) {
        clearReceiveQr();
        return;
    }
    drawQr(canvas, node("request").value);
    canvas.hidden = false;
    node("show-receive-qr").textContent = "Hide receive QR";
    node("show-receive-qr").setAttribute("aria-expanded", "true");
});

function scanQr(input, field, matches) {
    node(input).onchange = () => action(async () => {
        const file = node(input).files[0];
        node(input).value = "";
        if (!file) return;
        let value;
        try { value = (await readQr(file))?.trim(); } catch {}
        if (!value || value.length > node(field).maxLength || !matches.test(value)) {
            throw new PublicError("Could not read a matching QR. Choose a clear image under 12 MB, or paste the text.");
        }
        node(field).value = value;
        node(field).dispatchEvent(new Event("input"));
        node(field).focus();
        notice("QR read. Review the details before continuing.");
    });
}

scanQr("token-image", "token", /^cashu[AB]/);
scanQr("invoice-image", "invoice", /^(lightning:)?lnbc/i);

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
