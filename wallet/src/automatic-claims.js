import {forSdk} from "./amounts.js";
import {getEncodedToken} from "@cashu/cashu-ts";
import {unwrapEvent} from "nostr-tools/nip59";
import {finalizeEvent, getEventHash, getPublicKey, verifyEvent} from "nostr-tools/pure";
import {importToken, lockedProofsTo, publicKey, recoverPending} from "./wallet.js";

const queueLimit = 100;
const retryDelay = 5000;

function addressedTo(event, recipient) {
    return Array.isArray(event.tags) && event.tags.some(tag => tag[0] === "p" && tag[1] === recipient);
}

function toToken(wrap, receiver, config) {
    try {
        if (wrap?.kind !== 1059 || !addressedTo(wrap, receiver.pubkey) || !verifyEvent(wrap)) return;
        const rumor = unwrapEvent(wrap, receiver.secret);
        const lightning = rumor.pubkey === config.deliverySigner;
        if (rumor.kind !== 14 || (!lightning && !config.directCashu)
            || !addressedTo(rumor, receiver.pubkey) || rumor.id !== getEventHash(rumor)) return;
        const payment = JSON.parse(rumor.content);
        if (payment.id !== receiver.requestId || ![config.mint, config.mint + "/"].includes(payment.mint)
            || payment.unit !== "sat" || !Array.isArray(payment.proofs)
            || payment.proofs.length === 0 || payment.proofs.length > 64
            || (!lightning && !lockedProofsTo(payment.proofs, receiver.spendingKey))) return;
        return {id: wrap.id, token: getEncodedToken({mint: payment.mint, unit: payment.unit, proofs: payment.proofs.map(forSdk)}), lightning};
    } catch {
        // Relay messages are untrusted and can contain encrypted payment data.
        return;
    }
}

export function startAutomaticClaims(session, config, {canClaim, onChange, onStatus}) {
    const lifecycle = new AbortController();
    const {signal} = lifecycle;
    const queue = new Map();
    const seen = new Set();
    let socket;
    let reconnect;
    let scheduled;
    let processing = false;
    let delay = 1000;

    function runAfter(ms = 0) {
        if (!signal.aborted && !scheduled) {
            scheduled = setTimeout(() => {
                scheduled = undefined;
                void drain();
            }, ms);
        }
    }

    async function drain() {
        if (signal.aborted || processing) return;
        if (!canClaim()) {
            runAfter(retryDelay);
            return;
        }
        processing = true;
        try {
            const {state} = await session.read();
            signal.throwIfAborted();
            if (state.pending?.automatic) {
                const result = await recoverPending(session, config, signal);
                if (!signal.aborted) onChange(result);
                if (result.kind !== "credited" && result.kind !== "empty") {
                    runAfter(retryDelay);
                    return;
                }
            } else if (state.pending || state.restoreCheck) {
                if (queue.size) runAfter(retryDelay);
                return;
            }
            const item = queue.values().next().value;
            if (!item) return;
            if (!canClaim()) {
                runAfter(retryDelay);
                return;
            }
            try {
                const result = await importToken(session, config, item.token, item.lightning, signal, true);
                queue.delete(item.id);
                seen.add(item.id);
                if (seen.size > queueLimit * 2) seen.delete(seen.values().next().value);
                if (!signal.aborted) onChange(result);
                if (result.kind === "pending") {
                    runAfter(retryDelay);
                    return;
                }
            } catch {
                if (signal.aborted) return;
                item.failures++;
                queue.delete(item.id);
                if (item.lightning && item.failures < 3) queue.set(item.id, item);
                else if (item.lightning) onStatus("A payment could not be claimed automatically. Check your Lightning payments.");
                runAfter(retryDelay);
                return;
            }
            if (!signal.aborted) runAfter(queue.size ? 0 : retryDelay);
        } catch {
            if (!signal.aborted) runAfter(retryDelay);
        } finally {
            processing = false;
        }
    }

    function connect(receiver) {
        if (signal.aborted) return;
        const connection = new WebSocket(config.deliveryRelay);
        socket = connection;
        let subscription;
        let lastChallenge;
        let authId;
        let challenges = 0;
        let deadline;
        function expectResponse() {
            clearTimeout(deadline);
            deadline = setTimeout(() => connection.close(), 12000);
        }
        expectResponse();

        function subscribe() {
            if (subscription) connection.send(JSON.stringify(["CLOSE", subscription]));
            subscription = crypto.randomUUID();
            connection.send(JSON.stringify(["REQ", subscription, {
                kinds: [1059], "#p": [receiver.pubkey], limit: queueLimit,
            }]));
            expectResponse();
        }
        function connected() {
            clearTimeout(deadline);
            delay = 1000;
            onStatus("Automatic claiming is connected.");
        }
        connection.addEventListener("open", () => {
            if (!signal.aborted) subscribe();
        });
        connection.addEventListener("message", ({data}) => {
            if (signal.aborted || socket !== connection || typeof data !== "string"
                || data.length > 128 * 1024) return;
            let frame;
            try { frame = JSON.parse(data); } catch { return; }
            if (!Array.isArray(frame)) return;
            const [verb, id, value] = frame;
            if (verb === "AUTH") {
                const challenge = id;
                if (typeof challenge !== "string" || !challenge.length || challenge.length > 1024
                    || challenge === lastChallenge || challenges >= 3) return;
                challenges++;
                lastChallenge = challenge;
                // Authenticate the recipient's dedicated relay identity only.
                const event = finalizeEvent({
                    kind: 22242, created_at: Math.floor(Date.now() / 1000), content: "",
                    tags: [["relay", config.deliveryRelay], ["challenge", challenge]],
                }, receiver.secret);
                authId = event.id;
                connection.send(JSON.stringify(["AUTH", event]));
                expectResponse();
                return;
            }
            if (verb === "OK" && authId && id === authId) {
                authId = undefined;
                if (value === true) subscribe();
                else connection.close();
                return;
            }
            if (id !== subscription) return;
            if (verb === "CLOSED") {
                if (typeof value === "string" && value.startsWith("auth-required:")) {
                    onStatus("Waiting for the relay to authorize automatic claims.");
                    expectResponse();
                } else connection.close();
                return;
            }
            if (verb === "EOSE" && !authId) connected();
            if (verb !== "EVENT") return;
            const item = toToken(value, receiver, config);
            if (item && !seen.has(item.id) && !queue.has(item.id) && queue.size < queueLimit) {
                queue.set(item.id, {...item, failures: 0});
                runAfter();
            }
        });
        connection.addEventListener("close", () => {
            clearTimeout(deadline);
            if (signal.aborted || socket !== connection) return;
            onStatus("Automatic claiming is reconnecting.");
            reconnect = setTimeout(() => connect(receiver), delay);
            delay = Math.min(delay * 2, 30000);
        });
    }

    session.read().then(({state}) => {
        if (signal.aborted) return;
        const secret = Uint8Array.from(state.transport.match(/../g), pair => Number.parseInt(pair, 16));
        connect({secret, pubkey: getPublicKey(secret), requestId: state.requestId, spendingKey: publicKey(state.spending)});
        if (state.pending?.automatic) runAfter();
    }).catch(() => {
        if (!signal.aborted) onStatus("Automatic claiming is unavailable. Check your Lightning payments.");
    });
    return () => {
        lifecycle.abort();
        clearTimeout(scheduled);
        clearTimeout(reconnect);
        queue.clear();
        socket?.close();
    };
}
