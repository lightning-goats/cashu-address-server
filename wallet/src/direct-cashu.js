import {PaymentRequest} from "@cashu/cashu-ts";
import {secp256k1} from "@noble/curves/secp256k1.js";
import {bech32m} from "@scure/base";
import {decode as decodeNip19} from "nostr-tools/nip19";
import {wrapEvent} from "nostr-tools/nip59";
import {generateSecretKey} from "nostr-tools/pure";
import {canonicalLightningAddress, readAddressJson} from "./lightning-address.js";
import {SpendError} from "./spend.js";

function fullKey(value, prefix = "") {
    if (typeof value !== "string" || !/^(?:0[23])?[a-f0-9]{64}$/.test(value)) throw new Error();
    secp256k1.Point.fromHex(prefix + value);
}

function requestFields(bytes, allowed) {
    const fields = new Map();
    for (let offset = 0; offset < bytes.length;) {
        if (offset + 3 > bytes.length) throw new Error();
        const tag = bytes[offset];
        const start = offset + 3;
        const end = start + ((bytes[offset + 1] << 8) | bytes[offset + 2]);
        if (end > bytes.length || !allowed.includes(tag) || fields.has(tag)) throw new Error();
        fields.set(tag, bytes.subarray(start, end));
        offset = end;
    }
    return fields;
}

function creqBLock(encoded) {
    // cashu-ts 3.7.2 discards this field when decoding CREQB. Restore only the
    // same simple P2PK shape accepted by the server's locked-request parser.
    const {words} = bech32m.decode(encoded, 8192);
    const lock = requestFields(bech32m.fromWords(words), [1, 3, 4, 5, 6, 7, 8, 9]).get(8);
    if (!lock) throw new Error();
    const fields = requestFields(lock, [1, 2]);
    const kind = fields.get(1);
    const key = fields.get(2);
    if (kind?.length !== 1 || kind[0] !== 0 || key?.length !== 66) throw new Error();
    return {kind:"P2PK", data:new TextDecoder("utf-8", {fatal:true}).decode(key)};
}

export function parseDirectRequest(encoded, config) {
    try {
        if (typeof encoded !== "string" || encoded.length > 8192 ||
            !/^(?:creqA[A-Za-z0-9_-]+|CREQB[A-Z0-9]+|creqb[a-z0-9]+)$/.test(encoded)) throw new Error();
        const request = PaymentRequest.fromEncodedRequest(encoded);
        if (/^creqb/i.test(encoded)) request.nut10 = creqBLock(encoded);
        if (!/^[a-zA-Z0-9_-]{1,128}$/.test(request.id ?? "") || request.unit !== "sat" ||
            request.singleUse || request.amount !== undefined ||
            request.mints?.length !== 1 || request.mints[0].replace(/\/$/, "") !== config.mint ||
            request.nut10?.kind !== "P2PK" || !/^0[23][a-f0-9]{64}$/.test(request.nut10.data) ||
            request.nut10.tags?.length || request.transport?.length !== 1) throw new Error();
        fullKey(request.nut10.data);
        const [transport] = request.transport;
        if (transport.type !== "nostr" || transport.tags?.length !== 1 ||
            transport.tags[0].length !== 2 || transport.tags[0][0] !== "n" ||
            transport.tags[0][1] !== "17") throw new Error();
        const profile = decodeNip19(transport.target);
        if (profile.type !== "nprofile" || profile.data.relays.length !== 1 ||
            new URL(profile.data.relays[0]).href !== config.deliveryRelay) throw new Error();
        fullKey(profile.data.pubkey, "02");
        return {mint: config.mint, requestId: request.id, spendingKey: request.nut10.data, transportKey: profile.data.pubkey};
    } catch {
        throw new SpendError("This wallet’s direct Cashu request is invalid or uses an unsupported mint or relay.");
    }
}

export async function findDirectRecipient(input, config) {
    const {address, alias, origin} = canonicalLightningAddress(input);
    if (origin !== config.cas) return undefined;
    const url = new URL("/api/v1/direct-cashu/" + encodeURIComponent(alias), origin);
    const result = await readAddressJson(url, "direct Cashu lookup", {allowMissing: true});
    if (!result) return undefined;
    if (result.address !== address) throw new SpendError("The direct Cashu lookup returned a different address.");
    return {address, ...parseDirectRequest(result.direct_request, config)};
}

export function directGift(recipient, mint, proofs) {
    return wrapEvent({
        kind: 14,
        created_at: Math.floor(Date.now() / 1000),
        content: JSON.stringify({id: recipient.requestId, mint, unit: "sat", proofs}),
        tags: [["p", recipient.transportKey]],
    }, generateSecretKey(), recipient.transportKey);
}

export function sendDirectGift(event, relay) {
    return new Promise((resolve, reject) => {
        const socket = new WebSocket(relay);
        const timeout = setTimeout(finish, 8000, false);
        function finish(accepted) {
            clearTimeout(timeout);
            socket.close();
            if (accepted) resolve();
            else reject(new SpendError("Delivery was not confirmed. The saved Cashu transfer can be retried."));
        }
        socket.addEventListener("open", () => socket.send(JSON.stringify(["EVENT", event])));
        socket.addEventListener("error", () => finish(false));
        socket.addEventListener("close", () => finish(false));
        socket.addEventListener("message", ({data}) => {
            if (typeof data !== "string" || data.length > 4096) return;
            try {
                const [type, id, accepted] = JSON.parse(data);
                if (type === "OK" && id === event.id) finish(accepted === true);
            } catch { /* Ignore unrelated relay frames. */ }
        });
    });
}

export function sameDirectRecipient(before, after) {
    return after && before.address === after.address && before.mint === after.mint
        && before.requestId === after.requestId
        && before.spendingKey === after.spendingKey && before.transportKey === after.transportKey;
}
