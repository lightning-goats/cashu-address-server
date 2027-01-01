import {forSdk, mintBody, sats, stored, sum} from "./amounts.js";
import {Amount, JSONInt, getDecodedToken, hasValidDleq, Mint, OutputData, PaymentRequest, Wallet} from "@cashu/cashu-ts";
import {secp256k1} from "@noble/curves/secp256k1.js";
import {nprofileEncode} from "nostr-tools/nip19";
import {decode, encode, requireReconciled, withWalletWriter} from "./vault.js";
import {requireFreeSwap, classifyInternal} from "./internal-policy.js";

const encoder = new TextEncoder();
const hex = data => Array.from(data, byte => byte.toString(16).padStart(2, "0")).join("");
const secret = () => hex(secp256k1.utils.randomSecretKey());
export function publicKey(key) {
    if (typeof key !== "string" || !/^[0-9a-f]{64}$/.test(key)) throw new Error("Invalid wallet key.");
    return hex(secp256k1.getPublicKey(Uint8Array.from(key.match(/../g), pair => Number.parseInt(pair, 16)), true));
}
const all = (states, expected, count) => states.length === count && states.every(({state}) => state === expected);
export class SameMintLightningError extends Error {}
export const balance = state => sum(state.proofs);

// The SDK can retry NUT-19 cached endpoints. Submission and recovery are
// controlled by the persisted plan instead, with no hidden network retries.
export async function openMint(origin) {
    const allowedRead = /^\/v1\/(?:info|keys|keysets|keys\/[0-9a-f]{16,66}|melt\/quote\/bolt11\/[0-9a-f-]{36})$/;
    const allowedPost = new Set(["/v1/checkstate", "/v1/swap", "/v1/restore", "/v1/melt/quote/bolt11", "/v1/melt/bolt11"]);
    const mint = new Mint(origin, {customRequest: async ({endpoint, method = "GET", requestBody}) => {
        const url = new URL(endpoint);
        if (url.origin !== origin || url.search || url.hash || url.username || url.password ||
            !(method === "GET" && allowedRead.test(url.pathname) ||
              method === "POST" && allowedPost.has(url.pathname))) {
            throw new Error("The wallet refused an unexpected mint request.");
        }
        const body = mintBody(requestBody);
        const response = await fetch(url, {
            method, body, headers: body === undefined ? {} : {"Content-Type": "application/json"},
            redirect: "error", credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer",
            signal: AbortSignal.timeout(12000),
        });
        if (!response.ok) {
            if (url.pathname === "/v1/melt/quote/bolt11" && response.status === 400) {
                const refusal = await response.json().catch(() => null);
                if (refusal?.code === 10000 &&
                    ["address quotes require an external Lightning payment",
                     "project quotes require an external Lightning payment"].includes(refusal.detail)) {
                    throw new SameMintLightningError();
                }
            }
            throw new Error("The mint did not accept the wallet request.");
        }
        return JSONInt.parse(await response.text());
    }});
    const wallet = new Wallet(mint);
    await wallet.loadMint();
    return wallet;
}

export async function internalBalance(state,config) {
    const wallet = await openMint(config.mint);
    const {pending} = state;
    const held = pending?.kind === "melt" ? pending.payload.inputs : pending?.kind === "send" ? pending.inputs : [];
    const reserved = new Set(held.map(p => p.secret));
    const free = state.proofs.filter(p => !reserved.has(p.secret));
    if (state.restoreCheck || reserved.size !== held.length || free.length + reserved.size !== state.proofs.length ||
        new Set(state.proofs.map(p => p.secret)).size !== state.proofs.length) {
        throw new Error("Reconcile wallet inputs before reporting a balance.");
    }
    if (free.length) {
        const states = await wallet.checkProofsStates(free);
        if (!all(states, "UNSPENT", free.length)) throw new Error("Unverified balance.");
    }
    const {eligible, output} = await classifyInternal(wallet,free);
    const spendable_sat = sum(eligible);
    return {spendable_sat, reserved_sat:sum(held), other_sat:sum(free)-spendable_sat,
        pending_incoming_sat:pending && !pending.kind ? pending.amount : 0,
        pending_operation:Boolean(pending), zero_rate_ready:Boolean(output), unit:"sat"};
}

export function reconcileRestored(session, config) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        if (!state.restoreCheck) return {kind: "checked", spent: 0};
        if (state.pending) return {kind: "pending-operation"};
        if (new Set(state.proofs.map(proof => proof.secret)).size !== state.proofs.length) {
            throw new Error("The restored wallet contains repeated proofs.");
        }
        const wallet = await openMint(config.mint);
        const {unspent, pending, spent} = await wallet.groupProofsByState(state.proofs);
        if (unspent.length + pending.length + spent.length !== state.proofs.length) {
            throw new Error("The mint did not classify every restored proof.");
        }
        const invalid = new Set(spent.map(proof => proof.secret));
        await session.commit(box, {...state, proofs: state.proofs.filter(proof => !invalid.has(proof.secret)),
            restoreCheck: Boolean(pending.length)});
        return {kind: pending.length ? "pending-proofs" : "checked", spent: spent.length};
    });
}

export function newWallet() {
    return {spending: secret(), transport: secret(), requestId: crypto.randomUUID(), proofs: [], imported: [], pending: null};
}

export function receiveRequest(state, config) {
    const profile = nprofileEncode({pubkey: publicKey(state.transport).slice(2), relays: [config.relay]});
    return new PaymentRequest(
        [{type: "nostr", target: profile, tags: [["n", "17"]]}],
        state.requestId, undefined, "sat", [config.mint],
        undefined, false, {kind: "P2PK", data: publicKey(state.spending)},
    ).toEncodedCreqB();
}

export async function receiveFingerprint(state) {
    return lockFingerprint(publicKey(state.spending));
}

export async function lockFingerprint(key) {
    const bytes = Uint8Array.from(key.match(/../g), pair => Number.parseInt(pair, 16));
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    return hex(digest.subarray(0, 8));
}

export function isLockedTo(secret, recipient) {
    if (typeof secret !== "string" || secret.length > 512) return false;
    try {
        const lock = JSON.parse(secret);
        return Array.isArray(lock) && lock.length === 2 && lock[0] === "P2PK" &&
            lock[1]?.data === recipient && (lock[1].tags === undefined ||
                (Array.isArray(lock[1].tags) && lock[1].tags.length === 0));
    } catch {
        return false;
    }
}

export function lockedProofsTo(proofs, recipient) {
    return proofs.every(proof => isLockedTo(proof?.secret, recipient));
}

function readToken(encoded, keysets, config, spending, requireLocked) {
    if (typeof encoded !== "string" || encoded.length > 128 * 1024) throw new Error("The token is too large.");
    let token;
    try {
        token = getDecodedToken(encoded.trim(), keysets.map(({id}) => id));
    } catch {
        throw new Error("This is not a supported Cashu token.");
    }
    if (![config.mint, config.mint + "/"].includes(token.mint) ||
        token.unit !== "sat" || !token.proofs.length || token.proofs.length > 64) {
        throw new Error("Use a sat token from the configured mint.");
    }
    if (!requireLocked && token.proofs.every(proof => /^[a-f0-9]{64}$/i.test(proof.secret))) {
        return {token, locked: false};
    }
    const recipient = publicKey(spending);
    if (!lockedProofsTo(token.proofs, recipient)) throw new Error("This token is not locked exclusively to this wallet.");
    return {token, locked: true};
}

async function fingerprints(proofs) {
    return Promise.all(proofs.map(async ({secret}) =>
        hex(new Uint8Array(await crypto.subtle.digest("SHA-256", encoder.encode(secret))))));
}

// Match the exact original locked set on the two devices without sharing a
// proof, local operation ID, owner, relay identifier or free-form message.
// Encode a canonical unordered set so that replay and restore agree.
export async function directReference(mint,proofs) {
    const ids = await fingerprints(proofs);
    const value = JSON.stringify(["cas-direct-receipt-v1",mint,ids.sort()]);
    const digest = await crypto.subtle.digest("SHA-256",encoder.encode(value));
    return hex(new Uint8Array(digest,0,16));
}

function freeze(preview, ids) {
    if (!preview.keepOutputs?.length || preview.sendOutputs?.length || preview.unselectedProofs?.length ||
        sats(preview.amount) < 1) {
        throw new Error("The mint could not prepare this import.");
    }
    return {
        amount: sats(preview.amount), fees: sats(preview.fees), keysetId: preview.keysetId,
        ids, inputs: preview.inputs.map(stored),
        outputs: preview.keepOutputs.map(({blindedMessage, blindingFactor, secret}) => ({
            blindedMessage: stored(blindedMessage), blindingFactor: blindingFactor.toString(16), secret: encode(secret),
        })),
    };
}

function thaw(pending) {
    return {
        amount: Amount.from(pending.amount), fees: Amount.from(pending.fees), keysetId: pending.keysetId,
        inputs: pending.inputs.map(forSdk),
        keepOutputs: pending.outputs.map(output => new OutputData(
            forSdk(output.blindedMessage), BigInt("0x" + output.blindingFactor), decode(output.secret),
        )),
    };
}

async function verifiedOutputs(wallet, pending, proofs) {
    const expected = thaw(pending).keepOutputs;
    const keyset = await wallet.keyChain.ensureKeysetKeys(pending.keysetId);
    const amounts = new Map(expected.map(output => [new TextDecoder().decode(output.secret), sats(output.blindedMessage.amount)]));
    if (proofs.length !== amounts.size || proofs.length !== expected.length) {
        throw new Error("Mint output count differs from the pending swap.");
    }
    let total = 0;
    for (const proof of proofs) {
        if (proof.id !== pending.keysetId || sats(proof.amount) !== amounts.get(proof.secret) ||
            !proof.dleq || !hasValidDleq(proof, keyset)) {
            throw new Error("The mint response could not be matched to the pending swap.");
        }
        amounts.delete(proof.secret);
        total = sats(total + sats(proof.amount));
    }
    if (total !== pending.amount) throw new Error("Mint output value differs from the pending swap.");
}

async function commitOutputs(session, box, state, wallet, proofs) {
    await verifiedOutputs(wallet, state.pending, proofs);
    const count = state.pending.inputs.length;
    const states = await wallet.checkProofsStates([...state.pending.inputs, ...proofs]);
    if (!all(states.slice(0, count), "SPENT", count) || !all(states.slice(count), "UNSPENT", proofs.length)) {
        throw new Error("The mint could not confirm the original proof consumption and recovered outputs.");
    }
    const entry = {
        direction: "received", type: state.pending.receipt ? "lightning" : "cashu",
        at: Date.now(), amount: state.pending.amount, fee: state.pending.fees,
        ...(state.pending.direct && {direct:true, operation:state.pending.operation,
            reference:await directReference(box.mint,state.pending.inputs)}),
    };
    const next = {...state, pending: null, activity: [...(state.activity ?? []), entry],
        proofs: [...state.proofs, ...proofs.map(stored)], imported: [...state.imported, ...state.pending.ids]};
    await session.commit(box, next);
    return {kind: "credited", sats: state.pending.amount};
}

export function importToken(session, config, encoded, receipt = false, automaticSignal, requireLocked = receipt) {
    return withWalletWriter(async () => {
        automaticSignal?.throwIfAborted();
        const {box, state} = await session.read();
        requireReconciled(state);
        if (state.pending) throw new Error("Resolve the pending wallet operation before importing another token.");
        const wallet = await openMint(config.mint);
        const {token, locked} = readToken(encoded, wallet.keyChain.getKeysets(), config, state.spending, requireLocked);
        const ids = await fingerprints(token.proofs);
        if (new Set(ids).size !== ids.length) throw new Error("The token repeats an input proof.");
        const prior = ids.filter(id => state.imported.includes(id)).length;
        if (prior === ids.length) return {kind: "duplicate", sats: 0};
        if (prior) throw new Error("The token mixes new proofs with earlier imports.");
        if (!all(await wallet.checkProofsStates(token.proofs), "UNSPENT", ids.length)) {
            throw new Error("The mint does not report every original proof as unspent.");
        }
        for (const id of new Set(token.proofs.map(proof => proof.id))) {
            await wallet.keyChain.ensureKeysetKeys(id);
        }
        const preview = await wallet.prepareSwapToReceive(token, {requireDleq: true});
        if (locked) preview.inputs = wallet.signP2PKProofs(preview.inputs, state.spending, preview.keepOutputs);
        automaticSignal?.throwIfAborted();
        const direct = Boolean(automaticSignal && requireLocked && !receipt);
        const pending = {...freeze(preview, ids), receipt, ...(automaticSignal && {automatic: true}),
            ...(direct && {direct:true, operation:crypto.randomUUID()})};
        if (config.internalOnly && direct) {
            pending.internalOnly = true;
            await requireFreeSwap(wallet,pending);
            automaticSignal.throwIfAborted();
        }
        const next = {...state, pending};
        const saved = await session.commit(box, next);
        return submitPending(session, saved, next, wallet);
    });
}

async function submitPending(session, box, state, wallet) {
    try {
        const {keep} = await wallet.completeSwap(thaw(state.pending));
        return await commitOutputs(session, box, state, wallet, keep);
    } catch {
        // The request may have succeeded even if its response or local commit
        // failed. The persisted plan is the only plan that may be retried.
        return {kind: "pending"};
    }
}

export function recoverPending(session, config, automaticSignal) {
    return withWalletWriter(async () => {
        automaticSignal?.throwIfAborted();
        const {box, state} = await session.read();
        if (!state.pending || state.pending.kind) return {kind: "empty"};
        if (automaticSignal && !state.pending.automatic) return {kind: "empty"};
        const wallet = await openMint(config.mint);
        const plan = thaw(state.pending);
        const inputs = await wallet.checkProofsStates(plan.inputs);
        const expected = new Map(plan.keepOutputs.map(output => [output.blindedMessage.B_, output]));
        const response = await wallet.mint.restore({outputs: plan.keepOutputs.map(output => output.blindedMessage)});
        if (response.outputs.length !== response.signatures.length) return {kind: "pending"};
        if (response.outputs.length === 0 && all(inputs, "UNSPENT", plan.inputs.length)) {
            if (state.pending.internalOnly || (config.internalOnly && state.pending.direct)) {
                await requireFreeSwap(wallet,state.pending);
            }
            automaticSignal?.throwIfAborted();
            return submitPending(session, box, state, wallet);
        }
        if (!all(inputs, "SPENT", plan.inputs.length) || response.outputs.length !== expected.size) {
            return {kind: "pending"};
        }
        const keyset = await wallet.keyChain.ensureKeysetKeys(plan.keysetId);
        const proofs = [];
        for (const [index, entry] of response.outputs.entries()) {
            const output = expected.get(entry.B_);
            const signature = response.signatures[index];
            if (!output || !signature || entry.id !== output.blindedMessage.id ||
                sats(entry.amount) !== sats(output.blindedMessage.amount) || signature.id !== entry.id ||
                sats(signature.amount) !== sats(entry.amount) || !signature.dleq) return {kind: "pending"};
            proofs.push(output.toProof(signature, keyset));
            expected.delete(entry.B_);
        }
        return commitOutputs(session, box, state, wallet, proofs);
    });
}
