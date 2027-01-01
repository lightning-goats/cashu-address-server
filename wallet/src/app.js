import {verifyEvent} from "nostr-tools/pure";
import {npubEncode} from "nostr-tools/nip19";
import {sum} from "./amounts.js";
import {startAutomaticClaims} from "./automatic-claims.js";
import {startAutomaticInbox} from "./automatic-inbox.js";
import {casClient, CasError} from "./cas.js";
import {drawQr, readQr, scanCamera} from "./qr.js";
import {lightningAddressQr, paymentInput} from "./payment-input.js";
import {createVault, restoreVault, unlockVault, walletExists} from "./vault.js";
import {balance, importToken, internalBalance, newWallet, receiveFingerprint, receiveRequest, reconcileRestored, recoverPending} from "./wallet.js";
import {confirmSpend, recoverSpend, releaseExpiredSpend, reviewSpend, SpendError} from "./spend.js";
import {confirmCashuSend, readCashuHandoff, recoverCashuSend, reviewCashuSend} from "./cashu-send.js";
import {resolveLightningAddress} from "./lightning-address.js";
import {findDirectRecipient, parseDirectRequest, sameDirectRecipient} from "./direct-cashu.js";
import {deliverDirectCashu} from "./direct-delivery.js";
import {agentPanel} from "./agent-panel.js";
import {walletBinding} from "./agent-wallet.js";

const node = id => document.getElementById(id);
const controls = [...document.querySelectorAll("button, select, #spend-quiescent")];
let session;
let spendReview;
let spendRelease;
let sendReview;
let directReview;
let scannedRecipient;
let busy = false;
let enrollmentRequest;
let address;
let addressVersion;
let nextPayment;
let activityLimit = 10;
let stopAutomaticClaims;
let stopInboxSync;
let inboxAccess;
let deferredReceipt;
const notice = value => { node("status").textContent = value; };

const views = [...document.querySelectorAll("[data-wallet-view]")];
const navigation = [...document.querySelectorAll(".wallet-nav a")];

function showView(focus = false) {
    const view = views.find(panel => "#" + panel.id === location.hash) ?? node("home");
    for (const panel of views) panel.hidden = panel !== view;
    for (const link of navigation) {
        if (link.hash === "#" + view.id) link.setAttribute("aria-current", "page");
        else link.removeAttribute("aria-current");
    }
    if (focus && session) {
        window.scrollTo(0, 0);
        view.querySelector("h2[tabindex]")?.focus({preventScroll: true});
    }
}

window.addEventListener("hashchange", () => showView(true));

let installPrompt;
window.addEventListener("beforeinstallprompt", event => {
    event.preventDefault();
    installPrompt = event;
    node("install-wallet").hidden = false;
});
window.addEventListener("appinstalled", () => {
    installPrompt = undefined;
    node("install-wallet").hidden = true;
});
node("install-wallet").onclick = async () => {
    const prompt = installPrompt;
    installPrompt = undefined;
    node("install-wallet").hidden = true;
    await prompt?.prompt().catch(() => {});
};

if ("serviceWorker" in navigator) {
    void navigator.serviceWorker.register("/wallet-sw.js").catch(() => {});
}

async function loadRuntimeConfig(base) {
    if (location.origin !== base.origin || !window.isSecureContext) throw new Error();
    const response = await fetch("/wallet-config.json", {
        cache: "no-store", mode: "same-origin", redirect: "error",
    });
    if (!response.ok || response.headers.get("content-type")?.split(";")[0] !== "application/json") {
        throw new Error();
    }
    const {owner, relay, multipleAccounts, deliverySigner, directCashu, automaticInbox, internalOnly, privateAgent} = await response.json();
    if (typeof owner !== "string" || !/^[a-f0-9]{64}$/.test(owner) || typeof relay !== "string") {
        throw new Error();
    }
    const url = new URL(relay);
    if (url.protocol !== "wss:" || !url.hostname || url.username || url.password || url.hash || url.search || url.port) {
        throw new Error();
    }
    if (base.internalOnly && (internalOnly !== true || directCashu !== true || url.href !== base.deliveryRelay)) throw new Error();
    if (!base.internalOnly && internalOnly === true) throw new Error();
    if (Boolean(base.agentBridge) !== (privateAgent === true) ||
        (base.agentBridge && (!base.multipleAccounts || multipleAccounts !== true))) throw new Error();
    return {...base, owner, relay: url.href,
        multipleAccounts: base.multipleAccounts && multipleAccounts === true,
        directCashu: base.directCashu && directCashu === true && url.href === base.deliveryRelay,
        automaticInbox: base.automaticInbox && automaticInbox === true,
        deliverySigner: url.href === base.deliveryRelay && typeof deliverySigner === "string"
            && /^[a-f0-9]{64}$/.test(deliverySigner) ? deliverySigner : undefined};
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
if (baseConfig.directCashu) node("review-address").textContent = "Review payment";
if (baseConfig.internalOnly) node("review-address").textContent = "Review zero-fee Direct Cashu";
node("internal-note").hidden = !baseConfig.internalOnly;
if (baseConfig.internalOnly) {
    node("invoice-options").hidden = true;
    node("balance-label").textContent = "Available for zero-fee payments";
    node("cashu-send-title").textContent = "Saved Cashu transfers";
}
const agent = baseConfig.agentBridge && agentPanel({node,action,notice,render,
    context:() => ({session,config})});
window.addEventListener("pagehide", () => agent?.close());

function showAutomaticReceipt(active, result) {
    if (session !== active) return;
    if (busy) {
        if (result.kind === "credited" || result.kind === "pending") deferredReceipt = {active, result};
        return;
    }
    if (result.kind === "credited") notice(`Automatically credited ${result.sats} sats.`);
    if (result.kind === "pending") notice("Import pending. The wallet will check it automatically.");
    void render().catch(() => notice("Reopen the wallet to refresh its balance."));
}

function stopReceiving() {
    stopAutomaticClaims?.();
    stopInboxSync?.();
    stopAutomaticClaims = undefined;
    stopInboxSync = undefined;
    deferredReceipt = undefined;
    node("automatic-claim-status").hidden = true;
    node("automatic-inbox-status").hidden = true;
}

function startReceiving() {
    stopReceiving();
    if (!session) return;
    const active = session;
    const callbacks = {
        canClaim: () => session === active && !busy,
        onChange: result => showAutomaticReceipt(active, result),
    };
    if (config.deliverySigner || config.directCashu) {
        const status = node("automatic-claim-status");
        status.hidden = false;
        status.textContent = "Connecting to the receipt relay…";
        stopAutomaticClaims = startAutomaticClaims(active, config, {...callbacks,
            onStatus: message => { if (session === active) status.textContent = message; },
        });
    }
    if (config.automaticInbox) {
        const inboxStatus = node("automatic-inbox-status");
        inboxStatus.hidden = false;
        inboxStatus.textContent = inboxAccess ? "Connecting to the signed inbox…"
            : "Signed inbox sync is unavailable. You can still open your incoming payments.";
        if (inboxAccess) stopInboxSync = startAutomaticInbox(active, config, inboxAccess, {...callbacks,
            onStatus: message => { if (session === active) inboxStatus.textContent = message; },
        });
    }
}

window.addEventListener("pagehide", stopReceiving);
window.addEventListener("pageshow", event => { if (event.persisted) startReceiving(); });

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

let displayRevision = 0;
async function showInternalBalance(active,box,state,revision) {
    const label = node("internal-balance");
    try {
        const result = await internalBalance(state,config);
        const current = await active.read();
        if (revision !== displayRevision || session !== active || current.box.revision !== box.revision) return;
        node("balance").textContent = String(result.spendable_sat);
        label.hidden = result.zero_rate_ready && !result.other_sat;
        label.textContent = (result.zero_rate_ready ? "" : "No verified zero-rate output keyset. ") +
            result.other_sat + " other sats excluded. No automatic conversion.";
    } catch {
        if (revision === displayRevision && session === active) {
            label.hidden = false;
            label.textContent = "Balance unavailable. Check the mint and reopen the wallet.";
        }
    }
}

async function render() {
    const revision = ++displayRevision;
    node("active-owner").textContent = config.owner
        ? npubEncode(config.owner) : "Choose an account in your browser signer.";
    if (!session) {
        agent?.close();
        closeScanner();
        clearScannedRecipient();
        node("account-host").append(node("wallet-account"));
        node("recent-list").replaceChildren();
        node("pending-balance").hidden = true;
        node("internal-balance").hidden = true;
        node("internal-balance").textContent = "";
        node("balance").textContent = "0";
        node("access").hidden = true;
        node("wallet").hidden = true;
        const exists = config.owner ? await walletExists(config) : false;
        node("open").textContent = exists ? "Unlock wallet" : "Create wallet";
        node("new-help").hidden = exists;
        node("restore").hidden = exists;
        node("request").value = "";
        clearReceiveQr();
        clearTokenQr();
        node("token").value = "";
        node("passphrase").value = "";
        resetAddress();
        activityLimit = 10;
        node("activity-list").replaceChildren();
        for (const id of ["invoice", "address", "address-amount", "send-amount", "handoff-token"]) node(id).value = "";
        spendReview = undefined;
        spendRelease = undefined;
        sendReview = undefined;
        directReview = undefined;
        node("direct-list").replaceChildren();
        node("direct-address").textContent = "";
        node("access").hidden = !config.owner;
        return;
    }
    const {box, state} = await session.read();
    const binding = agent && await walletBinding(box);
    if (revision !== displayRevision) return;
    agent?.show(state,binding,box);
    const melt = state.pending?.kind === "melt";
    const send = state.pending?.kind === "send";
    const inputs = melt ? state.pending.payload.inputs : send ? state.pending.inputs : [];
    const reserved = sum(inputs);
    const blocked = Boolean(state.pending || state.restoreCheck);
    if (config.internalOnly && !state.restoreCheck) {
        node("balance").textContent = "…";
        node("internal-balance").hidden = true;
        void showInternalBalance(session,box,state,revision);
    } else {
        node("internal-balance").hidden = true;
        node("balance").textContent = state.restoreCheck ? "0" : (balance(state) - reserved).toString();
    }
    const pendingBalance = node("pending-balance");
    pendingBalance.hidden = !state.pending;
    if (state.pending) {
        pendingBalance.textContent = melt || send
            ? `Outgoing payment pending · ${reserved} sats reserved`
            : `Incoming claim pending · ${state.pending.amount} sats expected`;
    }
    renderActivity(state.activity ?? []);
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
    node("cashu-send-form").hidden = blocked || config.internalOnly;
    node("send-pending").hidden = !send;
    node("send-retry").hidden = true;
    if (blocked) {
        spendReview = undefined;
        sendReview = undefined;
        directReview = undefined;
        clearScannedRecipient();
    }
    if (melt) {
        node("pending-spend-amount").textContent = state.pending.quote.amount;
        node("pending-spend-maximum").textContent =
            state.pending.quote.amount + state.pending.quote.fee_reserve + state.pending.inputFee;
    }
    const bearer = (state.outbox ?? []).filter(item => !item.direct);
    node("handoff-list").replaceChildren(...bearer.map((item,index) =>
        new Option(`Send ${index+1} · ${item.amount} sats`,item.id)));
    node("cashu-handoffs").hidden = Boolean(state.restoreCheck || !bearer.length);
    const transfers = config.directCashu ? (state.outbox ?? []).filter(item => item.direct) : [];
    node("direct-list").replaceChildren(...transfers.map(item => new Option(
        `${item.direct.address} · ${item.amount} sats · ${item.delivered ? "Relay accepted" : "Needs delivery"}`, item.id)));
    node("direct-deliveries").hidden = Boolean(state.restoreCheck || !transfers.length);
    node("handoff-token").value = "";
    node("handoff-result").hidden = true;
    clearTokenQr();
    showSpendReview();
    showDirectReview();
    showSendReview();
    node("access").hidden = true;
    node("settings-account").append(node("wallet-account"));
    node("wallet-mint").textContent = "Mint: " + new URL(config.mint).hostname;
    node("wallet").hidden = false;
    showView();
}

function renderActivity(entries) {
    const rowFor = entry => {
        const row = document.createElement("li");
        const label = document.createElement("strong");
        label.textContent = `${entry.direction === "sent" ? "Sent" : "Received"} ${entry.amount} sats`;
        const detail = document.createElement("span");
        const method = entry.direct ? "Direct Cashu" : entry.type === "lightning" ? "Lightning" : "Cashu";
        detail.textContent = `${method} · ${entry.fee} sats fee`;
        const time = document.createElement("time");
        const date = new Date(entry.at);
        time.dateTime = date.toISOString();
        time.textContent = date.toLocaleString();
        row.append(label, detail, time);
        if (entry.direct && /^[a-f0-9]{32}$/.test(entry.reference)) {
            const reference = document.createElement("code");
            reference.textContent = entry.reference;
            const info = document.createElement("details");
            const summary = document.createElement("summary");
            summary.textContent = "Private receipt reference";
            info.append(summary,reference);
            row.append(info);
        }
        return row;
    };
    const rows = entries.slice(-activityLimit).reverse().map(rowFor);
    node("recent-list").replaceChildren(...entries.slice(-4).reverse().map(rowFor));
    node("recent-empty").hidden = rows.length !== 0;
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
        if (deferredReceipt) {
            const receipt = deferredReceipt;
            deferredReceipt = undefined;
            showAutomaticReceipt(receipt.active, receipt.result);
        }
    }
}
class PublicError extends Error {}

async function ensureOwner() {
    inboxAccess = undefined;
    try {
        if (location.origin !== config.origin || !window.isSecureContext) throw new Error("Open the approved wallet origin.");
        if (config.automaticInbox && cas) {
            try {
                inboxAccess = await cas.openAutomaticInbox();
                return;
            } catch (error) {
                if (!(error instanceof CasError) || ![0,404,429,502,503,504].includes(error.status)) throw error;
            }
        }
        await authorizeOwner();
    } catch {
        throw new PublicError("Approve the wallet with the configured NIP-07 owner to continue.");
    }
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
    stopReceiving();
    inboxAccess = undefined;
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

function showAddress(value, version) {
    address = value;
    addressVersion = version;
    node("direct-consent").hidden = !address || !config.directCashu || !Number.isSafeInteger(version);
    node("direct-consent").open = false;
    node("direct-consent-state").textContent = "";
    node("address-status").textContent = address || "Load your Lightning address with your Nostr signer.";
    node("copy-lightning-address").hidden = !address;
    node("show-lightning-qr").hidden = !address;
    node("show-lightning-qr").textContent = "Show Lightning QR";
    node("show-lightning-qr").setAttribute("aria-expanded", "false");
    node("lightning-qr").hidden = true;
    node("lightning-qr").width = node("lightning-qr").height = 0;
}

node("show-lightning-qr").onclick = () => action(async () => {
    if (!address) return;
    const canvas = node("lightning-qr");
    if (canvas.hidden) drawQr(canvas, lightningAddressQr(address));
    else canvas.width = canvas.height = 0;
    canvas.hidden = !canvas.hidden;
    node("show-lightning-qr").textContent = canvas.hidden ? "Show Lightning QR" : "Hide Lightning QR";
    node("show-lightning-qr").setAttribute("aria-expanded", String(!canvas.hidden));
});

function validAddress(value) {
    const domain = new URL(config.cas).hostname;
    return typeof value === "string" && value.endsWith("@" + domain) && /^[a-z0-9_-]{1,63}$/.test(value.split("@")[0]) && value.split("@").length === 2;
}

node("load-address").onclick = () => action(async () => {
    enrollmentRequest = undefined;
    node("address-review").hidden = true;
    const settings = await cas.settings();
    if (settings.route_version > 0 && validAddress(settings.address)) {
        showAddress(settings.address, settings.route_version);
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
    const expected = config.internalOnly ? settings.proposed_address : undefined;
    if (config.internalOnly && !validAddress(expected)) throw new PublicError("No verified invitation for this wallet.");
    enrollmentRequest = {request,expected};
    node("address-status").textContent = expected ? "Review " + expected : "This account has no Lightning address yet.";
    node("wallet-fingerprint").textContent = fingerprint;
    node("address-review").hidden = false;
});

node("save-address").onclick = () => action(async () => {
    const {request,expected} = enrollmentRequest ?? {};
    enrollmentRequest = undefined;
    node("address-review").hidden = true;
    if (!request || request !== receiveRequest((await session.read()).state, config)) {
        throw new PublicError("Load your address again to review the active receiving wallet.");
    }
    const saved = await cas.register(request,expected);
    if (saved.route_version !== 1 || !validAddress(saved.address) || (expected && saved.address !== expected)) {
        throw new PublicError("The address was not confirmed. Load your address before trying again.");
    }
    showAddress(saved.address, saved.route_version);
    notice("Lightning address ready.");
});

node("copy-lightning-address").onclick = () => action(async () => {
    if (address) await navigator.clipboard.writeText(address);
    notice("Lightning address copied.");
});

for (const [id, enabled] of [["enable-direct", true], ["disable-direct", false]]) {
    node(id).onclick = () => action(async () => {
        if (!config.directCashu || !address || !Number.isSafeInteger(addressVersion)) return;
        await cas.directCashu(address.split("@")[0], addressVersion, enabled);
        node("direct-consent-state").textContent = enabled
            ? "Direct Cashu payments are allowed for this address."
            : "Direct Cashu payments are disabled for this address.";
    });
}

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
        startReceiving();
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
    startReceiving();
});

node("lock").onclick = () => action(async () => {
    stopReceiving();
    inboxAccess = undefined;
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

let camera;
const scanStatus = message => { node("scan-status").textContent = message; };

function closeScanner() {
    camera?.abort();
    camera = undefined;
    node("scan-value").value = "";
    node("scan-image").value = "";
    node("scan-video").hidden = true;
    if (node("scan-dialog").open) node("scan-dialog").close();
}

function useScannedPayment(text) {
    let payment;
    try { payment = paymentInput(text); }
    catch (error) { scanStatus(error.message); return; }
    closeScanner();
    void action(async () => {
        if (node("spend-form").hidden || spendReview || directReview || sendReview) {
            throw new PublicError("Finish the pending operation or cancel your review before scanning another payment.");
        }
        if (payment.type === "token") {
            clearScannedRecipient();
            showSpendReview();
            if (location.hash !== "#receive") history.pushState(null, "", "#receive");
            showView();
            node("manual-claim").open = true;
            node("token").value = payment.value;
            node("token").focus();
            notice("Cashu token ready to import.");
            return;
        }
        if (payment.type === "request") {
            if (!config.directCashu) throw new PublicError("Cashu request payments are unavailable on this wallet.");
            const {mint, ...recipient} = parseDirectRequest(payment.value, config);
            if (mint !== config.mint) throw new SpendError("The recipient uses a different mint.");
            clearScannedRecipient();
            scannedRecipient = {...recipient, address:`Cashu-${recipient.spendingKey.slice(2, 14)}`};
            node("cashu-request-recipient").textContent = `Cashu request · ${scannedRecipient.address.slice(6)}`;
        } else {
            clearScannedRecipient();
        }
        if (location.hash !== "#send") history.pushState(null, "", "#send");
        showView();
        showSpendReview();
        if (payment.type === "request") {
            node("cashu-request-amount").focus();
            notice("Enter an amount for the Cashu request.");
        } else if (payment.type === "address") {
            node("address").value = payment.value;
            node("address-amount").focus();
            notice("Enter an amount for the Lightning address.");
        } else {
            node("invoice-options").open = true;
            node("invoice").value = payment.value;
            node("invoice").focus();
            await prepareInvoice();
        }
    });
}

for (const button of document.querySelectorAll("[data-scan]")) {
    button.onclick = () => {
        if (!session || node("scan-dialog").open) return;
        node("scan-dialog").showModal();
        const video = node("scan-video");
        video.hidden = false;
        scanStatus("Point your camera at a Lightning or Cashu QR code.");
        camera = new AbortController();
        const {signal} = camera;
        void scanCamera(video, signal, useScannedPayment).catch(() => {
            if (signal.aborted) return;
            video.hidden = true;
            scanStatus("Camera unavailable. Choose a QR image or paste the payment details.");
        });
    };
}
node("close-scanner").onclick = closeScanner;
node("scan-dialog").oncancel = event => { event.preventDefault(); closeScanner(); };
node("scan-image").onchange = async () => {
    const input = node("scan-image");
    const file = input.files[0];
    input.value = "";
    if (!file || !camera) return;
    const {signal} = camera;
    const text = await readQr(file).catch(() => undefined);
    if (signal.aborted) return;
    if (text) useScannedPayment(text);
    else scanStatus("Could not read a QR code. Choose a clear image under 12 MB or paste the details.");
};
node("scan-paste").onsubmit = event => {
    event.preventDefault();
    useScannedPayment(node("scan-value").value);
};
window.addEventListener("pagehide", closeScanner);
document.addEventListener("visibilitychange", () => { if (document.hidden) closeScanner(); });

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
    const hideInputs = Boolean(spendReview || directReview || node("spend-form").hidden);
    node("cashu-request-send").hidden = hideInputs || !scannedRecipient;
    node("address-form").hidden = hideInputs || Boolean(scannedRecipient);
    node("invoice-options").hidden = hideInputs || Boolean(scannedRecipient);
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

async function prepareInvoice() {
    spendReview = await reviewSpend(session, config, node("invoice").value);
    showSpendReview();
    notice("Review the amount and fees before paying.");
}

node("spend-form").onsubmit = event => {
    event.preventDefault();
    if (spendReview) return;
    action(prepareInvoice);
};

function clearScannedRecipient() {
    scannedRecipient = undefined;
    node("cashu-request-recipient").textContent = "";
    node("cashu-request-amount").value = "";
}

async function prepareDirectTransfer(recipient, amount, scanned = false) {
    if (config.internalOnly && scanned) throw new SpendError("Enter the verified internal address.");
    const {mint, ...direct} = recipient;
    if (mint && mint !== config.mint) throw new SpendError("The recipient uses a different mint.");
    const swap = await reviewCashuSend(session, config, amount, direct);
    if (!Number.isSafeInteger(swap.recipientFee) || swap.recipientFee < 0 || swap.recipientFee >= amount) {
        throw new SpendError("Increase the amount so the recipient receives at least 1 sat after the mint fee.");
    }
    directReview = {recipient, swap, scanned};
    showSpendReview();
    showDirectReview();
    notice("Review the recipient, amount and fee before sending.");
}

node("cashu-request-send").onsubmit = event => {
    event.preventDefault();
    if (!scannedRecipient || directReview || spendReview || sendReview) return;
    action(() => prepareDirectTransfer(scannedRecipient, node("cashu-request-amount").valueAsNumber, true));
};
node("cancel-cashu-request").onclick = () => {
    clearScannedRecipient();
    showSpendReview();
};

node("address-form").onsubmit = event => {
    event.preventDefault();
    if (spendReview || directReview || sendReview) return;
    action(async () => {
        const input = node("address").value;
        const amount = node("address-amount").valueAsNumber;
        if (config.directCashu) {
            const recipient = await findDirectRecipient(input, config);
            if (recipient) {
                await prepareDirectTransfer(recipient, amount);
                return;
            }
        }
        if (config.internalOnly) throw new SpendError("This confirmed internal route is unavailable. Nothing was sent.");
        const payee = await resolveLightningAddress(input, amount, config.addressOrigins);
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

function showDirectReview() {
    node("direct-review").hidden = !directReview;
    if (!directReview) return;
    const {recipient, scanned, swap: {pending, recipientFee}} = directReview;
    node("direct-address").textContent = scanned ? node("cashu-request-recipient").textContent : recipient.address;
    node("direct-amount").textContent = pending.amount;
    node("direct-fee").textContent = pending.fees;
    node("direct-total").textContent = pending.amount + pending.fees;
    node("direct-net").textContent = pending.amount - recipientFee;
}

node("cancel-direct").onclick = () => {
    directReview = undefined;
    showDirectReview();
    showSpendReview();
};

async function publishDirectTransfer(id) {
    try {
        await deliverDirectCashu(session, config, id);
        notice("Cashu transfer sent. The recipient can claim it in their wallet.");
    } catch {
        notice("Cashu transfer saved. Retry delivery from Saved Cashu transfers.");
    }
    await render();
    node("direct-list").value = id;
}

node("confirm-direct").onclick = () => action(async () => {
    if (!directReview || !config.directCashu) return;
    const {recipient, swap, scanned} = directReview;
    directReview = undefined;
    showDirectReview();
    showSpendReview();
    if (!config.internalOnly && !scanned && !sameDirectRecipient(recipient, await findDirectRecipient(recipient.address, config))) {
        throw new SpendError("This address changed its receiving details. Review a new transfer.");
    }
    const result = await confirmCashuSend(session, config, swap);
    if (scanned) clearScannedRecipient();
    node("address").value = "";
    node("address-amount").value = "";
    await render();
    if (result.kind === "ready") await publishDirectTransfer(result.id);
    else showSendResult(result);
});

node("retry-direct").onclick = () => action(async () => {
    if (config.directCashu) await publishDirectTransfer(node("direct-list").value);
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
    if (sendReview || directReview || spendReview) return;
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
        if (config.directCashu && result.kind === "ready" &&
            (await session.read()).state.outbox?.some(item => item.id === result.id && item.direct)) {
            await publishDirectTransfer(result.id);
        } else showSendResult(result);
    });
}

node("handoff-list").onchange = () => {
    node("handoff-token").value = "";
    node("handoff-result").hidden = true;
    clearTokenQr();
};

node("show-token").onclick = () => action(async () => {
    node("handoff-result").hidden = true;
    node("handoff-token").value = "";
    clearTokenQr();
    try {
        node("handoff-token").value = await readCashuHandoff(session,config,node("handoff-list").value);
    } catch {
        throw new PublicError("The saved token could not be confirmed unspent.");
    }
    node("handoff-result").hidden = false;
});

function clearTokenQr() {
    const canvas = node("token-qr");
    canvas.hidden = true;
    canvas.width = canvas.height = 0;
    node("show-token-qr").setAttribute("aria-expanded", "false");
    node("show-token-qr").textContent = "Show Cashu QR";
}

node("show-token-qr").onclick = () => action(async () => {
    const canvas = node("token-qr");
    if (!canvas.hidden) {
        clearTokenQr();
        return;
    }
    let token;
    try { token = await readCashuHandoff(session, config, node("handoff-list").value); }
    catch { throw new PublicError("The saved token could not be confirmed unspent."); }
    try { drawQr(canvas, token); }
    catch { throw new PublicError("This token is too large for one QR code. Copy it instead."); }
    canvas.hidden = false;
    node("show-token-qr").setAttribute("aria-expanded", "true");
    node("show-token-qr").textContent = "Hide Cashu QR";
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
