import {verifyEvent} from "nostr-tools/pure";
import {casClient, CasError} from "./cas.js";
import {createVault, restoreVault, unlockVault, walletExists} from "./vault.js";
import {balance, importToken, newWallet, receiveFingerprint, receiveRequest, recoverPending} from "./wallet.js";

const config = __WALLET_CONFIG__;
const node = id => document.getElementById(id);
const controls = [...document.querySelectorAll("button")];
let session;
let busy = false;
const cas = config.casReceive ? casClient(config) : undefined;
let enrollmentRequest;
let address;
let nextPayment;
const notice = value => { node("status").textContent = value; };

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
        resetAddress();
        return;
    }
    const {state} = await session.read();
    node("balance").textContent = balance(state).toString();
    node("request").value = receiveRequest(state, config);
    node("claim").hidden = Boolean(state.pending);
    node("pending").hidden = !state.pending;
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
        notice(error instanceof PublicError || error instanceof CasError
            ? error.message : "The wallet action could not be completed. Check the wallet state before retrying.");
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
    const status = payment.issued ? "Ready to claim" : payment.paid ? "Awaiting ecash issuance" : "Awaiting Lightning payment";
    row.append(document.createTextNode(`${payment.amount_msat / 1000} sats · ${status} · ${date.toLocaleString()}`));
    if (payment.issued && !["spent", "pending"].includes(payment.proof_state)) {
        const claim = document.createElement("button");
        claim.type = "button";
        claim.textContent = "Claim payment";
        claim.onclick = () => action(async () => {
            if ((await session.read()).state.pending) throw new PublicError("Recover the pending import before claiming another payment.");
            const {token} = await cas.export(payment.operation);
            const result = await importToken(session, config, token);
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
    notice("Backup restored. Check the balance and recover any pending import.");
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
