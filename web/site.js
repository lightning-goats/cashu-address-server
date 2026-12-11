import {decryptToken, encryptToken, MAX_RECOVERY_FILE_BYTES} from "/cas/assets/recovery.mjs";

const byId = (id) => document.getElementById(id);
const privatePilot = document.body.hasAttribute("data-private-pilot");
let routeVersion = 0;
let routePreview = "";
let reviewedOwner;
let settingsOwner;
let settingsAddress;
let nextBefore = null;
let exportTrigger = null;
let pendingSigner = null;
let busy = false;

function notice(text, error = false) {
    byId("status").textContent = text;
    byId("status").dataset.error = String(error);
}

async function run(action) {
    if (busy) return;
    busy = true;
    notice("");
    try {
        await action();
    } catch (error) {
        notice(error.message || "The request could not be completed.", true);
        byId("status").focus();
    } finally {
        busy = false;
    }
}

async function result(response) {
    if (!response.ok) {
        let message = "Service unavailable. Try again shortly.";
        if (response.status === 404) message = "This service or address is unavailable.";
        try {
            const body = await response.json();
            if (typeof body.error === "string") message = body.error;
        } catch (_) {}
        throw new Error(message);
    }
    return response.json();
}

function post(path, body) {
    return fetch(path, {
        method: "POST", headers: {"Content-Type": "application/json"}, body,
        cache: "no-store", referrerPolicy: "no-referrer",
    }).then(result);
}

function nostrAuthorization(event) {
    return "Nostr " + btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(event))));
}

async function sign(path, challengePath, challengeInput, payload, verifyTransport = false, expectedOwner) {
    const {sign_url: challenge} = await post(challengePath, JSON.stringify(challengeInput));
    const url = new URL(challenge);
    if (url.origin !== window.location.origin || url.pathname !== path || !url.searchParams.has("challenge")) {
        throw new Error("The server returned an invalid signing challenge.");
    }
    const body = JSON.stringify(payload);
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(body));
    const hex = Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
    const unsigned = {
        created_at: Math.floor(Date.now() / 1000), kind: 27235, content: "",
        tags: [["u", url.href], ["method", "POST"], ["payload", hex]],
    };
    const signed = window.nostr?.signEvent
        ? await window.nostr.signEvent(unsigned) : await mobileSign(unsigned);
    if (expectedOwner && signed?.pubkey !== expectedOwner) {
        throw new Error("Your signer changed accounts. Select the reviewed account or load settings again.");
    }
    const headers = {"Content-Type": "application/json", "Authorization": nostrAuthorization(signed)};
    if (verifyTransport) {
        await confirmRecoveryTransport();
        const proof = {...unsigned, created_at: Math.floor(Date.now() / 1000)};
        const transport = window.nostr?.signEvent ? await window.nostr.signEvent(proof) : await mobileSign(proof);
        headers["X-CAS-Transport-Authorization"] = nostrAuthorization(transport);
    }
    return fetch(url.href, {
        method: "POST", body, cache: "no-store", referrerPolicy: "no-referrer",
        headers,
    }).then(result);
}

function mobileSign(unsigned) {
    return new Promise((resolve, reject) => {
        const uri = "nostrsigner:" + encodeURIComponent(JSON.stringify(unsigned))
            + "?type=sign_event&returnType=event&compressionType=none";
        byId("mobile-signer").href = uri;
        byId("signer-panel").hidden = false;
        byId("mobile-signer").focus();
        const timer = setTimeout(() => {
            clearSigner();
            reject(new Error("The signing challenge expired. Start again."));
        }, 100000);
        pendingSigner = {resolve, reject, timer, kind: unsigned.kind};
    });
}

function clearSigner() {
    if (pendingSigner) clearTimeout(pendingSigner.timer);
    pendingSigner = null;
    byId("signed-result").value = "";
    byId("signer-panel").hidden = true;
    byId("mobile-signer").removeAttribute("href");
}

byId("submit-signed").addEventListener("click", () => {
    if (!pendingSigner) return;
    try {
        const input = JSON.parse(byId("signed-result").value);
        const signed = typeof input.event === "string" ? JSON.parse(input.event) : input.event || input;
        if (signed.kind !== pendingSigner.kind || typeof signed.sig !== "string") throw new Error();
        const {resolve} = pendingSigner;
        clearSigner();
        resolve(signed);
    } catch (_) {
        notice("Paste the complete signed event JSON.", true);
    }
});

byId("cancel-sign").addEventListener("click", () => {
    if (!pendingSigner) return;
    const {reject} = pendingSigner;
    clearSigner();
    reject(new Error("Signing canceled."));
});

function showAddress(address, visible) {
    if (!address) return;
    clearProfileUpdate();
    byId("route-result").hidden = false;
    byId("saved-address").textContent = address;
    byId("open-payment").href = "/@" + encodeURIComponent(address.split("@")[0]);
    byId("open-payment").hidden = !visible;
}

async function routeOwner() {
    if (typeof window.nostr?.getPublicKey !== "function") return undefined;
    const key = await window.nostr.getPublicKey();
    if (!/^[a-f0-9]{64}$/.test(key)) throw new Error("Select a valid account in your Nostr signer.");
    return key;
}

byId("read-settings").addEventListener("click", () => run(async () => {
    const owner = await routeOwner();
    const saved = await sign("/api/v1/account/settings", "/api/v1/account/settings/challenge", {}, {}, false, owner);
    invalidatePreview();
    settingsOwner = owner;
    settingsAddress = saved.address;
    routeVersion = saved.route_version;
    byId("show-page").checked = saved.profile.visible;
    byId("direct-request").checked = saved.disclose_direct_request;
    byId("publish-nip05").checked = saved.profile.publish_nip05;
    reviewSharing();
    byId("display-name").value = saved.profile.display_name;
    byId("about").value = saved.profile.about;
    byId("website").value = saved.profile.website;
    showAddress(saved.address, saved.profile.visible);
    notice(saved.address ? "Settings loaded. Paste or scan the locked wallet request to confirm changes." : "No address yet. Preview your wallet to begin.");
}));

function invalidatePreview() {
    routePreview = "";
    reviewedOwner = undefined;
    byId("fingerprint").hidden = true;
    byId("save-route").disabled = true;
    walletRequestError("");
}

function walletRequestError(message) {
    byId("wallet-request-error").textContent = message;
    byId("wallet-request-error").hidden = !message;
    byId("wallet-request").setAttribute("aria-invalid", String(Boolean(message)));
}

function reviewSharing() {
    const page = byId("show-page").checked;
    byId("direct-request").disabled = !page;
    const sharing = [];
    if (page) sharing.push("Payment page");
    if (page && byId("direct-request").checked) sharing.push("Direct Cashu request");
    if (byId("publish-nip05").checked) sharing.push("Nostr address lookup");
    byId("review-sharing").textContent = sharing.join(", ") || "Sharing off";
}

for (const id of ["show-page", "direct-request", "publish-nip05"]) {
    byId(id).addEventListener("change", reviewSharing);
}

let nutzapRevision = 0;

async function nutzapSettings(payload) {
    const path = "/api/v1/account/nutzap";
    const result = await sign(path, path + "/challenge", {}, payload);
    nutzapRevision = result.revision;
    byId("nutzap-form").hidden = false;
    byId("nutzap-hide").hidden = !result.capability;
    notice(result.capability ? "Nutzap details are enabled for your public payment page." : "Nutzap details are hidden.");
}

byId("nutzap-read").onclick = () => run(() => nutzapSettings({action: "read"}));
byId("nutzap-hide").onclick = () => run(() => nutzapSettings({action: "hide", revision: nutzapRevision}));
byId("nutzap-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const input = byId("nutzap-event");
        if (!input.value.trim()) throw new Error("Paste the signed event from your wallet first.");
        await nutzapSettings({action: "publish", revision: nutzapRevision, event: input.value.trim()});
        input.value = "";
    });
};
byId("wallet-request").addEventListener("input", invalidatePreview);

byId("qr-file").addEventListener("change", () => run(async () => {
    const file = byId("qr-file").files[0];
    byId("qr-file").value = "";
    if (!file) return;
    if (file.size > 12 * 1024 * 1024) throw new Error("Choose an image under 12 MB.");
    const image = await createImageBitmap(file);
    try {
        const canvas = document.createElement("canvas");
        const scale = Math.min(1, 1200 / Math.max(image.width, image.height));
        canvas.width = Math.max(1, Math.floor(image.width * scale));
        canvas.height = Math.max(1, Math.floor(image.height * scale));
        const ctx = canvas.getContext("2d");
        ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
        const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height);
        const scan = window.jsQR(pixels.data, pixels.width, pixels.height);
        if (!scan || !/^(creqA|creqb)/i.test(scan.data) || scan.data.length > 8192) {
            throw new Error("No locked Cashu request found. Try a sharper image or paste the request.");
        }
        invalidatePreview();
        byId("wallet-request").value = scan.data;
        notice("Wallet request scanned. Preview it to check the spending key.");
    } finally {
        image.close();
    }
}));

byId("preview-route").addEventListener("click", () => run(async () => {
    invalidatePreview();
    const request = byId("wallet-request").value.trim();
    let preview;
    try {
        if (!/^(creqA|creqb)/i.test(request)) throw new Error("Paste an amountless Receive Locked Ecash request.");
        preview = await post("/api/v1/account/preview", JSON.stringify({wallet_request: request}));
    } catch (error) {
        if (request !== byId("wallet-request").value.trim()) return;
        walletRequestError(error.message || "The wallet request could not be verified.");
        byId("wallet-request").focus();
        return;
    }
    const owner = await routeOwner();
    if (settingsOwner && owner !== settingsOwner) throw new Error("Your signer changed accounts. Load settings for the selected account before continuing.");
    if (request !== byId("wallet-request").value.trim()) return;
    routePreview = request;
    reviewedOwner = owner;
    byId("review-account").textContent = owner ?? "Confirm in your signer";
    byId("review-address").textContent = settingsAddress ?? "Assigned when you sign";
    byId("fingerprint-value").textContent = preview.fingerprint;
    reviewSharing();
    byId("fingerprint").hidden = false;
    byId("save-route").disabled = false;
    byId("route-review-heading").focus();
}));

function applyProfileSuggestion(suggestion) {
    byId("display-name").value = suggestion.display_name || suggestion.name || "";
    byId("about").value = suggestion.about || "";
    byId("website").value = suggestion.website || "";
    byId("profile-picture-hint").textContent = suggestion.picture ? "Profile picture URL " + suggestion.picture : "";
    byId("profile-picture-hint").hidden = !suggestion.picture;
    notice("Review the suggested profile fields before saving.");
}

byId("import-profile").addEventListener("click", () => run(async () => {
    applyProfileSuggestion(await post("/api/v1/account/profile-suggestion", byId("kind0").value.trim()));
}));

const profileFetch = byId("fetch-profile");
profileFetch.hidden = typeof window.nostr?.getPublicKey !== "function";
profileFetch.onclick = () => run(async () => {
    const author = await window.nostr.getPublicKey();
    if (!/^[a-f0-9]{64}$/.test(author)) throw new Error("Use a Nostr signer with a valid public key.");
    const response = await fetch("/api/v1/profile-relay/" + author, {cache: "no-store", referrerPolicy: "no-referrer"});
    if (!response.ok) throw new Error("No signed profile was available from the configured relays. You can paste one from your Nostr client.");
    const found = await response.json();
    if (found.suggestion.public_key !== author) throw new Error("The profile author does not match your signer.");
    byId("kind0").value = JSON.stringify(found.event);
    clearProfileUpdate();
    applyProfileSuggestion(found.suggestion);
});

let profileUpdate;
let signedProfileUpdate;
function clearProfileUpdate() {
    profileUpdate = undefined;
    signedProfileUpdate = undefined;
    byId("nostr-update-review").hidden = true;
    byId("nostr-update-result").hidden = true;
    byId("signed-profile-update").value = "";
}
byId("kind0").addEventListener("input", clearProfileUpdate);
byId("replace-nostr-address").addEventListener("change", clearProfileUpdate);
byId("prepare-nostr-update").onclick = () => run(async () => {
    clearProfileUpdate();
    const event = byId("kind0").value.trim();
    if (!event) throw new Error("Load your current signed Nostr profile first.");
    const address = byId("saved-address").textContent;
    const replace = byId("replace-nostr-address").checked;
    const proposal = await post("/api/v1/account/profile-proposal", JSON.stringify({event, address, replace}));
    if (event !== byId("kind0").value.trim() || replace !== byId("replace-nostr-address").checked) return;
    profileUpdate = {proposal, previous: event, address};
    const previous = proposal.previous_address || "No previous Lightning address";
    byId("nostr-update-addresses").textContent = previous + " → " + address;
    byId("nostr-update-review").hidden = false;
});
byId("sign-nostr-update").onclick = () => run(async () => {
    const update = profileUpdate;
    if (!update) return;
    const {proposal, previous, address} = update;
    const {author, kind, created_at, tags, content} = proposal;
    const reviewedTags = JSON.stringify(tags);
    const unsigned = {kind, created_at, tags: JSON.parse(reviewedTags), content};
    const signed = window.nostr?.signEvent ? await window.nostr.signEvent(unsigned) : await mobileSign(unsigned);
    if (profileUpdate !== update) return;
    if (signed.pubkey !== author || signed.kind !== kind || signed.created_at !== created_at
        || signed.content !== content || JSON.stringify(signed.tags) !== reviewedTags) {
        throw new Error("The signer returned a different profile update.");
    }
    const encoded = JSON.stringify(signed);
    await post("/api/v1/account/profile-suggestion", encoded);
    if (profileUpdate !== update) return;
    signedProfileUpdate = {previous, address, signed: encoded};
    byId("signed-profile-update").value = encoded;
    byId("nostr-update-result").hidden = false;
    notice("Profile update signed. Review it before publishing.");
});
byId("publish-nostr-update").onclick = () => run(async () => {
    const update = signedProfileUpdate;
    if (!update) return;
    const outcome = await post("/api/v1/profile-relay/publish", JSON.stringify(update));
    if (update !== signedProfileUpdate) return;
    const event = JSON.parse(update.signed);
    if (outcome.event_id !== event.id) throw new Error("The relay response did not match the signed update.");
    if (outcome.accepted === 0) {
        notice("No configured write relay confirmed the update. Check your current profile before retrying.", true);
    } else {
        notice(`${outcome.accepted} of ${outcome.attempted} configured write relays confirmed this update.`);
    }
});
copy("copy-nostr-update", () => byId("signed-profile-update").value);

byId("route-form").addEventListener("submit", (event) => {
    event.preventDefault();
    run(async () => {
        if (!routePreview || routePreview !== byId("wallet-request").value.trim()) {
            throw new Error("Preview the wallet request before signing.");
        }
        const visible = byId("show-page").checked;
        const data = {
            wallet_request: routePreview, expected_version: routeVersion,
            disclose_direct_request: visible && byId("direct-request").checked,
            profile: {
                visible, publish_nip05: byId("publish-nip05").checked,
                display_name: byId("display-name").value, about: byId("about").value,
                website: byId("website").value,
            },
        };
        const saved = await sign("/api/v1/account/route", "/api/v1/account/challenge", {}, data, false, reviewedOwner);
        routeVersion = saved.route_version;
        settingsOwner = reviewedOwner;
        settingsAddress = saved.address;
        showAddress(saved.address, visible);
        invalidatePreview();
        byId("wallet-request").value = "";
        notice("Address saved.");
    });
});

function qr(canvas, text) {
    const encoded = window.qrcode(0, "M");
    encoded.addData(text);
    encoded.make();
    const dots = encoded.getModuleCount();
    const scale = 5;
    canvas.width = canvas.height = (dots + 8) * scale;
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = "#000";
    for (let row = 0; row < dots; row++) {
        for (let column = 0; column < dots; column++) {
            if (encoded.isDark(row, column)) ctx.fillRect((column + 4) * scale, (row + 4) * scale, scale, scale);
        }
    }
}
function clearExport() {
    exportTrigger = null;
    byId("export-result").hidden = true;
    byId("export-token").value = "";
    byId("export-recovery-code").hidden = true;
    byId("export-code").value = "";
    const canvas = byId("token-qr");
    canvas.getContext("2d").clearRect(0, 0, canvas.width, canvas.height);
    canvas.hidden = true;
}
byId("hide-token").addEventListener("click", () => {
    const trigger = exportTrigger;
    clearExport();
    (trigger?.isConnected ? trigger : byId("load-inbox")).focus();
});
window.addEventListener("pagehide", clearExport);
byId("download-recovery-file").onclick = () => run(async () => {
    const token = byId("export-token").value;
    const {file, code} = await encryptToken(token);
    if (byId("export-token").value !== token) return;
    const url = URL.createObjectURL(new Blob([file], {type: "application/octet-stream"}));
    const download = document.createElement("a");
    download.href = url;
    download.download = "cashu-recovery.casecash";
    download.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    byId("export-code").value = code;
    byId("export-recovery-code").hidden = false;
    byId("export-code").focus();
    notice("Encrypted file prepared. Save the new recovery code separately.");
});

function hideOpenedToken() {
    byId("open-recovery-result").hidden = true;
    byId("opened-recovery-token").value = "";
}

function resetRecoveryFile() {
    byId("open-recovery-form").reset();
    hideOpenedToken();
}

byId("open-recovery-file").onchange = hideOpenedToken;
byId("open-recovery-code").oninput = hideOpenedToken;
byId("clear-open-recovery").onclick = resetRecoveryFile;
window.addEventListener("pagehide", resetRecoveryFile);
byId("open-recovery-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        hideOpenedToken();
        const picker = byId("open-recovery-file");
        const file = picker.files[0];
        const input = byId("open-recovery-code");
        const code = input.value;
        if (!file || file.size > MAX_RECOVERY_FILE_BYTES) throw new Error("Choose a supported Cashu recovery file.");
        const token = await decryptToken(new Uint8Array(await file.arrayBuffer()), code);
        if (picker.files[0] !== file || input.value !== code) return;
        input.value = "";
        byId("opened-recovery-token").value = token;
        byId("open-recovery-result").hidden = false;
        notice("Recovery file opened. Copy the token into your wallet.");
    });
};
byId("show-token-qr").addEventListener("click", () => run(async () => {
    try {
        qr(byId("token-qr"), byId("export-token").value);
        byId("token-qr").hidden = false;
    } catch (_) {
        throw new Error("The token is too large for one QR code. Copy the token text instead.");
    }
}));

function inboxRequest(action, body) {
    const suffix = action === "list" ? "" : "/" + action;
    return sign("/api/v1/inbox" + suffix, "/api/v1/inbox/challenge", {action}, body, action === "retarget");
}

function confirmRecoveryTransport() {
    const panel = byId("recovery-transport-confirm");
    const proceed = byId("sign-recovery-transport");
    const cancel = byId("cancel-recovery-transport");
    panel.hidden = false;
    proceed.focus();
    return new Promise((resolve, reject) => {
        const finish = (callback) => {
            clearTimeout(timer);
            panel.hidden = true;
            proceed.onclick = cancel.onclick = null;
            callback();
        };
        const timer = setTimeout(() => finish(() => reject(new Error("Start a fresh recovery request."))), 90000);
        proceed.onclick = () => finish(resolve);
        cancel.onclick = () => finish(() => reject(new Error("Recovery request canceled.")));
    });
}

let recoveryOperation;
function clearRecoveryTransport() {
    recoveryOperation = undefined;
    byId("recovery-wallet-request").value = "";
    byId("recovery-transport-form").hidden = true;
}
byId("recovery-transport-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        if (!recoveryOperation) return;
        const wallet_request = byId("recovery-wallet-request").value.trim();
        if (!wallet_request) throw new Error("Paste the new wallet’s locked request.");
        const data = await inboxRequest("retarget", {operation: recoveryOperation, wallet_request});
        if (data.refresh_scheduled) clearRecoveryTransport();
        notice(data.refresh_scheduled ? "Delivery to the verified inbox is scheduled after a mint proof check." : "Recovery could not be scheduled. Check the payment status and try again later.");
    });
};

async function showInbox(before) {
    clearExport();
    clearRecoveryTransport();
    const data = await inboxRequest("list", before ? {before} : {});
    const list = byId("payment-list");
    list.replaceChildren();
    nextBefore = data.next_before;
    byId("next-page").hidden = !nextBefore;
    byId("inbox-empty").hidden = data.payments.length !== 0;
    for (const payment of data.payments) {
        const item = document.createElement("li");
        const amount = document.createElement("strong");
        amount.textContent = `${payment.amount_msat / 1000} sats`;
        const status = document.createElement("p");
        const received = payment.issued ? "Ecash issued" : payment.paid ? "Lightning payment received" : "Awaiting Lightning payment";
        status.textContent = received + " · " + new Date(payment.created_unix * 1000).toLocaleString();
        item.append(amount, status);
        if (payment.issued) {
            const delivery = document.createElement("p");
            const last = payment.last_sent_unix ? new Date(payment.last_sent_unix * 1000).toLocaleString() : "No relay attempts yet";
            delivery.textContent = `${(payment.proof_state || "unknown").replaceAll("_", " ")} · ${payment.relay_acknowledgments} relay ACKs · ${last}`;
            item.append(delivery);
            const actions = document.createElement("div");
            actions.className = "actions";
            const recover = document.createElement("button");
            recover.textContent = "Export unspent ecash";
            recover.onclick = () => run(async () => {
                clearExport();
                const data = await inboxRequest("export", {operation: payment.operation});
                exportTrigger = recover;
                byId("export-token").value = data.token;
                byId("export-result").hidden = false;
                byId("export-token").focus();
            });
            actions.append(recover);
            if (!privatePilot) {
                const retry = document.createElement("button");
                retry.textContent = "Retry wallet delivery";
                retry.onclick = () => run(async () => {
                    const data = await inboxRequest("retry", {operation: payment.operation});
                    notice(data.refresh_scheduled ? "Delivery retry scheduled." : "No additional retry was scheduled.");
                });
                actions.append(retry);
            }
            if (!privatePilot && data.retarget_enabled && payment.proof_state !== "spent") {
                const retarget = document.createElement("button");
                retarget.textContent = "Send to a new inbox";
                retarget.onclick = () => {
                    if (busy) return;
                    clearRecoveryTransport();
                    clearExport();
                    recoveryOperation = payment.operation;
                    byId("recovery-transport-form").hidden = false;
                    byId("recovery-wallet-request").focus();
                };
                actions.append(retarget);
            }
            item.append(actions);
        }
        list.append(item);
    }
}
async function loadInboxPage(before) {
    await showInbox(before);
    byId("inbox-heading").focus();
}
byId("load-inbox").onclick = () => run(() => loadInboxPage(null));
byId("next-page").onclick = () => run(() => loadInboxPage(nextBefore));

function copy(id, text) {
    byId(id).onclick = () => run(async () => {
        await navigator.clipboard.writeText(text());
        notice("Copied.");
    });
}
copy("copy-address", () => byId("saved-address").textContent);
copy("copy-token", () => byId("export-token").value);
copy("copy-export-code", () => byId("export-code").value);
copy("copy-opened-token", () => byId("opened-recovery-token").value);

const memberApi = "/api/v1/membership";
let memberCatalog;
let memberDraft;
let memberOrder;

function memberRequest(action, route, payload) {
    return sign(memberApi + route, memberApi + "/challenge", {action}, payload);
}

function memberDate(unix) {
    return new Intl.DateTimeFormat(undefined, {dateStyle: "medium", timeStyle: "short"}).format(unix * 1000);
}

async function loadMembership() {
    const data = await memberRequest("entitlement", "/entitlement", {});
    const term = data.member;
    byId("member-state").textContent = !term ? "Free plan" : term.state === "active"
        ? "Member until " + memberDate(term.active_until_unix)
        : term.state === "grace" ? "Member grace period until " + memberDate(term.grace_until_unix)
            : "Membership expired. Renew to reactivate your aliases.";
    byId("member-aliases").replaceChildren(...data.aliases.map((name) => {
        const item = document.createElement("li");
        item.textContent = name + "@" + window.location.hostname;
        return item;
    }));
    byId("member-alias-form").hidden = !term || term.state !== "active" || data.aliases.length >= term.alias_limit;
    byId("prior-member-order").replaceChildren(...data.recent_orders.map((operation) => new Option(operation, operation)));
    byId("member-history").hidden = data.recent_orders.length === 0;
    showCreator(data.creator || {});
}

function showCreator(data) {
    const preferences = data.preferences || {};
    const campaigns = data.campaigns || [];
    const active = Number.isInteger(data.creator_alias_limit);
    if (active) {
        byId("member-state").textContent = "Creator until " + memberDate(data.term.active_until_unix);
    }
    byId("member-preferences").hidden = false;
    byId("renewal-reminders").checked = !!preferences.renewal_reminders;
    byId("creator-reports-consent").checked = !!preferences.creator_reports;
    byId("creator-reports-option").hidden = !active && !preferences.creator_reports;
    byId("member-notices").replaceChildren(...(data.notices || []).map((notice) => {
        const item = document.createElement("li");
        item.textContent = (notice.plan === "organization" ? "Organization" : notice.plan === "creator" ? "Creator" : "Member")
            + (notice.state === "grace" ? " grace ends " : " term ends ") + memberDate(notice.expires_unix) + ".";
        return item;
    }));
    byId("creator-tools").hidden = !active;
    byId("creator-report-tools").hidden = !active || !preferences.creator_reports;
    byId("creator-campaign-form").hidden = !active || campaigns.length >= data.creator_alias_limit;
    byId("creator-overlay-form").hidden = campaigns.length === 0;
    byId("creator-campaigns").replaceChildren(...campaigns.map((name) => {
        const item = document.createElement("li");
        item.textContent = name + "@" + window.location.hostname;
        return item;
    }));
    byId("creator-overlay-campaign").replaceChildren(...campaigns.map((name) => new Option(name, name)));
    byId("creator-webhooks").hidden = campaigns.length === 0;
    byId("webhook-form").hidden = !active || !data.webhooks_enabled || campaigns.length === 0;
    byId("webhook-campaign").replaceChildren(...campaigns.map((name) => new Option(name, name)));
    byId("creator-overlay-links").replaceChildren(...(data.overlays || []).map((entry) => {
        const item = document.createElement("li");
        item.textContent = entry.campaign + " until " + memberDate(entry.expires_unix) + " ";
        const button = document.createElement("button");
        button.textContent = "Revoke";
        button.onclick = () => run(async () => {
            await memberRequest("overlay_revoke", "/overlay-revoke", {id: entry.id});
            item.remove();
            hideOverlayLink();
            notice("OBS link revoked.");
        });
        item.append(button);
        return item;
    }));
}

async function showWebhooks() {
    const {subscriptions} = await memberRequest("webhooks", "/webhooks", {});
    const entries = subscriptions.map((subscription) => {
        const item = document.createElement("li");
        const description = document.createElement("p");
        description.textContent = subscription.campaign + " · " + subscription.destination;
        const counts = document.createElement("p");
        counts.textContent = subscription.pending.toLocaleString() + " pending · "
            + subscription.delivered.toLocaleString() + " delivered · " + subscription.exhausted.toLocaleString()
            + " exhausted · " + subscription.overflow_count.toLocaleString() + " skipped at queue capacity";
        const revoke = document.createElement("button");
        revoke.type = "button";
        revoke.textContent = "Revoke webhook";
        revoke.onclick = () => run(async () => {
            await memberRequest("webhook_revoke", "/webhook-revoke", {id: subscription.id});
            item.remove();
            notice("Webhook revoked.");
        });
        item.append(description, counts, revoke);
        return item;
    });
    byId("webhook-subscriptions").replaceChildren(...entries);
    if (entries.length === 0) notice("No active webhook subscriptions.");
}

byId("load-webhooks").onclick = () => run(showWebhooks);
byId("webhook-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        await memberRequest("webhook", "/webhook", {
            campaign: byId("webhook-campaign").value,
            destination: byId("webhook-destination").value.trim(),
            share_amount: byId("webhook-amount").checked,
        });
        byId("webhook-destination").value = "";
        byId("webhook-amount").checked = false;
        notice("Webhook saved. Sign to view its delivery status.");
    });
};

function hideOverlayLink() {
    byId("creator-overlay-link").value = "";
    byId("creator-overlay-link").hidden = true;
    byId("creator-overlay-link-label").hidden = true;
}

byId("member-preferences").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const creatorReports = byId("creator-reports-consent").checked;
        await memberRequest("preferences", "/preferences", {
            renewal_reminders: byId("renewal-reminders").checked, creator_reports: creatorReports,
        });
        if (!creatorReports) {
            byId("creator-report-tools").hidden = true;
            byId("creator-report").replaceChildren();
            hideOverlayLink();
        }
        notice("Preferences saved. Sign to reload your membership.");
    });
};
byId("creator-campaign-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const {campaign} = await memberRequest("campaign", "/campaign", {alias: byId("creator-campaign-name").value.trim()});
        byId("creator-campaign-name").value = "";
        notice(campaign + " is active. Sign to reload your campaigns.");
    });
};
byId("view-creator-report").onclick = () => run(async () => {
    const {rows} = await memberRequest("report", "/report", {days: byId("creator-report-days").valueAsNumber});
    const entries = rows.map((row) => {
        const item = document.createElement("li");
        item.textContent = row.day + " UTC · " + row.campaign + " · " + row.received_sats.toLocaleString()
            + " sats received · " + row.issued_sats.toLocaleString() + " sats issued";
        return item;
    });
    byId("creator-report").replaceChildren(...entries);
    if (entries.length === 0) notice("No settled campaign payments in this window.");
});
byId("download-creator-report").onclick = () => run(async () => {
    const {csv} = await memberRequest("report_csv", "/report-csv", {days: byId("creator-report-days").valueAsNumber});
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([csv], {type: "text/csv;charset=utf-8"}));
    link.download = "cashu-campaign-report.csv";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
});
byId("creator-overlay-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const campaign = byId("creator-overlay-campaign").value;
        const goal = byId("creator-overlay-goal").valueAsNumber;
        const {token} = await memberRequest("overlay_create", "/overlay-create", {campaign, goal_sats: goal, hours: 24});
        byId("creator-overlay-link").value = window.location.origin + "/cas/overlay#" + token;
        byId("creator-overlay-link").hidden = false;
        byId("creator-overlay-link-label").hidden = false;
        byId("creator-overlay-link").select();
        notice("Copy this private browser-source URL. Sign to reload the list of revocable links.");
    });
};

function showOrderCatalog() {
    const plan = byId("member-plan").value;
    const offer = plan === "member"
        ? (memberCatalog.accepting_orders ? memberCatalog : null)
        : memberCatalog[plan + "_offer"];
    byId("member-order-form").hidden = !offer;
    byId("member-order-alias-label").hidden = plan !== "member";
    byId("member-order-alias").hidden = plan !== "member";
    if (!offer) return;
    const duration = offer.term_seconds % 86400 === 0
        ? (offer.term_seconds / 86400).toLocaleString() + " days" : offer.term_seconds.toLocaleString() + " seconds";
    byId("member-price").textContent = offer.amount_sat.toLocaleString() + " sats for " + duration + ".";
}
byId("member-plan").onchange = showOrderCatalog;

function showMemberOrder(order) {
    memberOrder = order.operation;
    byId("member-checkout").hidden = false;
    byId("member-order-form").hidden = true;
    const settled = order.settled_unix !== null;
    byId("member-checkout-state").textContent = settled
        ? "Payment confirmed. This order added membership through " + memberDate(order.granted_until_unix)
            + (order.alias && !order.alias_activated ? ". The requested alias is unavailable. Choose another in Membership." : ".")
        : order.checkout
            ? order.amount_sat.toLocaleString() + " sats. Checkout closes " + memberDate(order.expires_unix) + "."
            : "Checkout closed or temporarily unavailable. If you paid, check again for confirmation.";
    const invoice = order.rail === "lightning" ? order.checkout : null;
    const target = invoice ? "lightning:" + invoice : order.checkout;
    byId("member-invoice").textContent = invoice || "";
    byId("member-invoice").hidden = !invoice;
    byId("copy-member-invoice").hidden = !invoice;
    const wallet = byId("member-wallet");
    wallet.removeAttribute("href");
    wallet.hidden = !target || (!invoice && new URL(target).protocol !== "https:");
    if (!wallet.hidden) {
        wallet.href = target;
        wallet.textContent = invoice ? "Open Lightning wallet" : "Open Cashu checkout";
    }
}

byId("load-member").onclick = () => run(loadMembership);
byId("member-order-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const rail = byId("member-rail").value;
        const plan = byId("member-plan").value;
        const alias = plan === "member" ? byId("member-order-alias").value.trim() || null : null;
        if (!memberDraft || memberDraft.rail !== rail || memberDraft.alias !== alias || memberDraft.plan !== plan) {
            memberDraft = {operation: crypto.randomUUID(), rail, alias, plan};
        }
        const order = await memberRequest("open", "/orders", memberDraft);
        memberDraft = null;
        showMemberOrder(order);
    });
};
byId("member-alias-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const {alias} = await memberRequest("alias", "/alias", {alias: byId("member-alias-name").value.trim()});
        byId("member-alias-name").value = "";
        byId("member-alias-form").hidden = true;
        notice(alias + " is active. Sign to reload your aliases.");
    });
};
byId("open-prior-member-order").onclick = () => run(async () => {
    const operation = byId("prior-member-order").value;
    if (operation) showMemberOrder(await memberRequest("status", "/order-status", {operation}));
});
byId("refresh-member-order").onclick = () => run(async () => {
    if (memberOrder) showMemberOrder(await memberRequest("status", "/order-status", {operation: memberOrder}));
});
byId("close-member-order").onclick = () => {
    memberOrder = null;
    byId("member-checkout").hidden = true;
    byId("member-invoice").textContent = "";
    byId("member-wallet").removeAttribute("href");
    if (memberCatalog) showOrderCatalog();
};
copy("copy-member-invoice", () => byId("member-invoice").textContent);

async function loadMemberCatalog(path) {
    const response = await fetch(memberApi + "/catalog", {cache: "no-store", referrerPolicy: "no-referrer"});
    if (!response.ok) return;
    memberCatalog = await response.json();
    byId("member-nav").hidden = false;
    if (path === "/cas/member") {
        const picker = byId("member-plan");
        picker.hidden = !memberCatalog.creator_offer && !memberCatalog.organization_offer;
        byId("member-plan-label").hidden = picker.hidden;
        picker.options[0].disabled = !memberCatalog.accepting_orders;
        picker.options[1].disabled = !memberCatalog.creator_offer;
        picker.options[2].disabled = !memberCatalog.organization_offer;
        if (!memberCatalog.accepting_orders) {
            if (memberCatalog.creator_offer) picker.value = "creator";
            else if (memberCatalog.organization_offer) picker.value = "organization";
        }
        showOrderCatalog();
    }
}

const organizationApi = "/api/v1/organization";
let managedDomains = [];

function organizationRequest(action, payload) {
    return sign(organizationApi + "/" + action.replaceAll("_", "-"), organizationApi + "/challenge", {action}, payload);
}

function listLine(text) {
    const node = document.createElement("li");
    node.textContent = text;
    return node;
}

function showOrganizationAdmin() {
    const domain = byId("organization-managed-domain").value;
    byId("organization-admin").hidden = !managedDomains.some((item) => item.domain === domain && item.can_delegate);
    byId("organization-recipient-list").replaceChildren();
}
byId("organization-managed-domain").onchange = showOrganizationAdmin;

byId("organization-load").onclick = () => run(async () => {
    const {domains} = await organizationRequest("domains", {});
    managedDomains = domains;
    byId("organization-domains").replaceChildren(...domains.map((entry) =>
        listLine(entry.domain + (entry.routable ? " · verified until " + memberDate(entry.verified_until_unix) : " · DNS proof or paid term needs attention"))
    ));
    byId("organization-managed-domain").replaceChildren(...domains.map((entry) => new Option(entry.domain, entry.domain)));
    byId("organization-recipients").hidden = domains.length === 0;
    showOrganizationAdmin();
});

byId("organization-proof").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const domain = byId("organization-domain").value.trim().toLowerCase();
        if (event.submitter?.name === "verify") {
            await organizationRequest("verify", {domain});
            byId("organization-txt-name").value = byId("organization-txt-value").value = "";
            byId("organization-proof-result").hidden = true;
            notice("DNS proof verified. Sign to reload the domain list.");
        } else {
            const proof = await organizationRequest("begin", {domain});
            byId("organization-txt-name").value = proof.name;
            byId("organization-txt-value").value = proof.value;
            byId("organization-proof-result").hidden = false;
        }
    });
};

byId("organization-invite").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const domain = byId("organization-managed-domain").value;
        const name = byId("organization-recipient-name").value.trim();
        const recipient = byId("organization-recipient-key").value.trim();
        await organizationRequest("invite", {domain, name, recipient});
        notice("The recipient can now sign to accept the invitation.");
    });
};

byId("organization-admin").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        const domain = byId("organization-managed-domain").value;
        const identity = byId("organization-admin-key").value.trim();
        const enabled = event.submitter?.name === "grant";
        await organizationRequest("admin", {domain, identity, enabled});
        notice(enabled ? "Administrator granted." : "Administrator revoked.");
    });
};

byId("organization-load-recipients").onclick = () => run(async () => {
    const domain = byId("organization-managed-domain").value;
    const {recipients} = await organizationRequest("recipients", {domain});
    byId("organization-recipient-list").replaceChildren(...recipients.map((entry) => {
        const item = listLine(entry.name + "@" + domain + " · " + entry.recipient
            + (entry.revoked ? " · revoked " : entry.accepted ? " · accepted " : " · invited "));
        if (!entry.revoked) {
            const remove = document.createElement("button");
            remove.textContent = "Revoke recipient binding";
            remove.onclick = () => run(async () => {
                await organizationRequest("revoke", {domain, name: entry.name});
                item.append(" Future payments paused.");
                remove.remove();
            });
            item.append(remove);
        }
        return item;
    }));
});

byId("organization-load-invites").onclick = () => run(async () => {
    const {invitations} = await organizationRequest("invitations", {});
    byId("organization-invite-list").replaceChildren(...invitations.map((entry) => {
        const item = listLine(entry.name + "@" + entry.domain + " ");
        if (entry.accepted) {
            item.append("Accepted. Set up your wallet on the verified custom domain after the operator provisions HTTPS.");
        } else {
            const accept = document.createElement("button");
            accept.textContent = "Sign to accept";
            accept.onclick = () => run(async () => {
                await organizationRequest("accept", {domain: entry.domain, name: entry.name});
                accept.remove();
                item.append("Accepted. Set up your wallet on the verified custom domain after the operator provisions HTTPS.");
            });
            item.append(accept);
        }
        return item;
    }));
});

byId("organization-token-scope").onchange = () => {
    const settlements = byId("organization-token-scope").value === "settlements";
    byId("organization-token-recipient").hidden = !settlements;
    byId("organization-token-alias").required = settlements;
};

function hideOrganizationToken() {
    byId("organization-token-value").value = "";
    byId("organization-token-result").hidden = true;
}
byId("organization-hide-token").onclick = hideOrganizationToken;

byId("organization-token-form").onsubmit = (event) => {
    event.preventDefault();
    run(async () => {
        hideOrganizationToken();
        const scope = byId("organization-token-scope").value;
        const settlements = scope === "settlements";
        const request = {
            domain: byId("organization-token-domain").value.trim().toLowerCase(),
            scope, hours: 24,
            alias: settlements ? byId("organization-token-alias").value.trim() : null,
            share_amount: settlements && byId("organization-token-share").checked,
        };
        const {token} = await organizationRequest("token_create", request);
        byId("organization-token-value").value = token;
        byId("organization-token-result").hidden = false;
        byId("organization-token-value").select();
        notice("Copy the bearer token now. Future lists show its scope and expiration.");
    });
};

byId("organization-load-tokens").onclick = () => run(async () => {
    const {tokens} = await organizationRequest("tokens", {});
    byId("organization-token-list").replaceChildren(...tokens.map((entry) => {
        const subject = entry.alias ? entry.alias + "@" + entry.domain : entry.domain;
        const scope = entry.scope === "settlements" ? "settlements" : "status";
        const item = listLine(subject + " · " + scope + " until " + memberDate(entry.expires_unix) + " ");
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = "Revoke automation token";
        button.onclick = () => run(async () => {
            await organizationRequest("token_revoke", {id: entry.id});
            item.remove();
            hideOrganizationToken();
            notice("Automation token revoked.");
        });
        item.append(button);
        return item;
    }));
});

async function showOrganizationLink() {
    const response = await fetch(organizationApi + "/available", {cache: "no-store", referrerPolicy: "no-referrer"});
    if (response.ok) byId("organization-nav").hidden = false;
}

async function renderOverlay() {
    byId("overlay").hidden = false;
    document.body.classList.add("overlay-view");
    const token = window.location.hash.slice(1);
    history.replaceState(null, "", window.location.pathname);
    if (!/^[0-9a-f]{64}$/.test(token)) return;
    const bar = byId("overlay-progress");
    const total = byId("overlay-total");
    let failures = 0;
    async function refresh() {
        try {
            const response = await fetch(memberApi + "/overlay", {
                headers: {Authorization: "Bearer " + token}, cache: "no-store", referrerPolicy: "no-referrer",
            });
            if (response.status === 404) {
                total.textContent = "Campaign goal unavailable";
                bar.hidden = true;
                return;
            }
            const data = await result(response);
            failures = 0;
            total.textContent = data.received_sats.toLocaleString() + " / " + data.goal_sats.toLocaleString() + " sats";
            bar.max = data.goal_sats;
            bar.value = data.received_sats;
            bar.hidden = false;
            setTimeout(refresh, 30_000);
        } catch (_) {
            total.textContent = "Campaign goal unavailable";
            bar.hidden = true;
            failures++;
            if (failures <= 5) setTimeout(refresh, Math.min(30_000, 1000 * 2 ** failures));
        }
    }
    await refresh();
}

async function showPayment(name) {
    const response = await fetch("/api/v1/address/" + encodeURIComponent(name), {cache: "no-store"});
    const data = await result(response);
    byId("payment-name").textContent = data.display_name || data.address;
    byId("payment-about").textContent = data.about;
    if (data.website && new URL(data.website).protocol === "https:") {
        byId("payment-website").href = data.website;
        byId("payment-website").hidden = false;
    }
    byId("payment-address").textContent = data.address;
    byId("lightning-link").href = "lightning:" + data.lnurl;
    qr(byId("lightning-qr"), data.lnurl);
    copy("copy-lightning", () => data.address);
    copy("copy-lnurl", () => data.lnurl);
    byId("payment-options").hidden = false;
    if (data.nutzap) {
        byId("nutzap-author").textContent = data.nutzap.author;
        byId("nutzap-key").textContent = data.nutzap.receiving_key;
        byId("nutzap-mints").replaceChildren(...data.nutzap.sat_mints.map(listLine));
        byId("nutzap-relays").replaceChildren(...data.nutzap.relays.map(listLine));
        byId("nutzap-option").hidden = false;
    }
    if (data.direct_request) {
        try {
            qr(byId("cashu-qr"), data.direct_request);
        } catch (_) {
            byId("cashu-qr").hidden = true;
        }
        copy("copy-cashu", () => data.direct_request);
        byId("cashu-option").hidden = false;
    }
}

const path = window.location.pathname;
async function applyAppearance() {
    const response = await fetch("/cas/assets/appearance.json", {cache: "no-store"});
    if (!response.ok) return;
    const appearance = await response.json();
    if (appearance.lightning_goats === true) {
        document.documentElement.classList.add("lightning-goats");
        document.title = "Cashu Address · Lightning Goats";
        byId("brand-name").textContent = "Lightning Goats Cashu";
        const logo = byId("brand-logo");
        logo.src = "/cas/assets/lightning-goats.png";
        logo.hidden = false;
    }
    if (appearance.wallet_url) {
        const wallet = new URL(appearance.wallet_url);
        if (wallet.protocol !== "https:" || wallet.username || wallet.password) return;
        for (const link of document.querySelectorAll(".wallet-link")) {
            link.href = wallet.href;
            link.hidden = false;
        }
    }
    if (appearance.landing_url && appearance.service_url) {
        const landing = new URL(appearance.landing_url);
        const service = new URL(appearance.service_url);
        if (landing.protocol !== "https:" || service.protocol !== "https:") return;
        byId("landing-link").href = landing.href;
        for (const link of document.querySelectorAll(".address-service-link")) {
            link.href = new URL(link.getAttribute("href"), service).href;
        }
        if (location.origin === landing.origin && landing.origin !== service.origin) {
            const note = byId("address-site-note");
            note.textContent = "Address setup and your signed inbox open on " + service.host + ".";
            note.hidden = false;
        }
    }
}

applyAppearance().catch(() => {});
if (path === "/cas/overlay") {
    renderOverlay();
} else if (path === "/cas/recovery") {
    byId("recovery").hidden = false;
} else if (path.startsWith("/@")) {
    byId("payment").hidden = false;
    run(() => showPayment(decodeURIComponent(path.slice(2))));
} else {
    const section = path === "/cas/setup" ? "setup" : path === "/cas/inbox" ? "inbox"
        : path === "/cas/member" ? "member" : path === "/cas/organization" ? "organization" : "home";
    byId(section).hidden = false;
    loadMemberCatalog(path).catch(() => {});
    showOrganizationLink().catch(() => {});
}
