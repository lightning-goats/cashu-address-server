import {verifyEvent} from "nostr-tools/pure";

const encoder = new TextEncoder();
const paths = {
    settings: ["/api/v1/account/settings/challenge", "/api/v1/account/settings"],
    register: ["/api/v1/account/challenge", "/api/v1/account/route"],
    directCashu: ["/api/v1/account/direct-cashu/challenge", "/api/v1/account/direct-cashu"],
    list: ["/api/v1/inbox/challenge", "/api/v1/inbox"],
    export: ["/api/v1/inbox/challenge", "/api/v1/inbox/export"],
    automatic: ["/api/v1/inbox/automatic/challenge", "/api/v1/inbox/automatic/session"],
};

export class CasError extends Error {
    constructor(message, status) {
        super(message);
        this.status = status;
    }
}

export function casClient({cas, owner}) {
    async function post(target, body, authorization, signal) {
        const headers = {"Content-Type": "application/json"};
        if (authorization) headers.Authorization = authorization;
        let response;
        try {
            response = await fetch(target, {
                method: "POST", headers, body, credentials: "omit",
                cache: "no-store", redirect: "error", referrerPolicy: "no-referrer",
                signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(15000)]) : AbortSignal.timeout(15000),
            });
        } catch {
            throw new CasError("The address service is unavailable. Check the latest status before retrying.", 0);
        }
        if (!response.ok) {
            const messages = {
                401: "Sign with the wallet’s Nostr account and try the action again.",
                404: "This address action or payment is unavailable.",
                409: "The address or payment has changed. Reload its status before retrying.",
            };
            throw new CasError(messages[response.status] || "The address service could not complete this action.", response.status);
        }
        if (response.status === 204) return;
        try {
            return await response.json();
        } catch {
            throw new CasError("The address service returned an unreadable response.");
        }
    }

    async function signed(action, payload) {
        const signer = window.nostr;
        const checkOwner = async () => {
            if (!signer || signer !== window.nostr || await signer.getPublicKey() !== owner) {
                throw new CasError("Select this wallet’s Nostr account in your browser signer.");
            }
        };
        await checkOwner();
        const [challengePath, signedPath] = paths[action];
        const input = action === "list" || action === "export" ? {action} : {};
        const reply = await post(cas + challengePath, JSON.stringify(input));
        let url;
        try { url = new URL(reply?.sign_url); } catch {}
        if (!url || url.origin !== cas || url.pathname !== signedPath || url.username
            || url.password || url.hash || [...url.searchParams].length !== 1
            || !/^[A-Za-z0-9_-]{43}$/.test(url.searchParams.get("challenge"))) {
            throw new CasError("The address service returned an invalid signing challenge.", 502);
        }
        const body = JSON.stringify(payload);
        const hash = await crypto.subtle.digest("SHA-256", encoder.encode(body));
        const digest = Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("");
        const event = {
            kind: 27235, created_at: Math.floor(Date.now() / 1000), content: "",
            tags: [["u", url.href], ["method", "POST"], ["payload", digest]],
        };
        let signedEvent;
        try { signedEvent = structuredClone(await signer.signEvent(structuredClone(event))); }
        catch { throw new CasError("Signing was canceled or unavailable. Start the action again when the signer is ready."); }
        await checkOwner();
        if (signedEvent?.pubkey !== owner || signedEvent.kind !== event.kind
            || signedEvent.content !== "" || signedEvent.created_at !== event.created_at
            || JSON.stringify(signedEvent.tags) !== JSON.stringify(event.tags) || !verifyEvent(signedEvent)) {
            throw new CasError("The signer did not authorize this address action.");
        }
        try {
            return await post(url.href, body, "Nostr " + btoa(JSON.stringify(signedEvent)));
        } catch (error) {
            // The signed event was verified locally. Inbox availability cannot
            // take away access to the owner's local wallet.
            if (action === "automatic" && error instanceof CasError) return;
            throw error;
        }
    }

    async function openAutomaticInbox() {
        const session = await signed("automatic", {});
        if (typeof session?.token !== "string" || !/^(?:[a-f0-9]{64}|[A-Za-z0-9_-]{43})$/.test(session.token)
            || !Number.isSafeInteger(session.expires_in) || session.expires_in < 1 || session.expires_in > 28800) {
            return undefined;
        }
        const send = (path, payload, signal) => post(cas + "/api/v1/inbox/automatic/" + path,
            JSON.stringify(payload), "Bearer " + session.token, signal);
        return {
            expires: Date.now() + session.expires_in * 1000,
            poll: (before, signal) => send("poll", before ? {before} : {}, signal),
            export: (operation, signal) => send("export", {operation}, signal),
        };
    }

    return {
        openAutomaticInbox,
        settings: () => signed("settings", {}),
        preview: request => post(cas + "/api/v1/account/preview", JSON.stringify({wallet_request: request})),
        register: (request, expected) => signed("register", {
            wallet_request: request, expected_version: 0, disclose_direct_request: false,
            ...(expected ? {expected_address:expected} : {
                profile: {visible: false, publish_nip05: false, display_name: "", about: "", website: ""},
            }),
        }),
        directCashu: (alias, route_version, enabled) => signed("directCashu", {alias, route_version, enabled}),
        list: before => signed("list", before ? {before} : {}),
        export: operation => signed("export", {operation}),
    };
}
