import {forSdk, sats, stored, sum} from "./amounts.js";
import {Amount, getEncodedToken, hasValidDleq, OutputData} from "@cashu/cashu-ts";
import {secp256k1} from "@noble/curves/secp256k1.js";
import {decode, encode, requireReconciled, withWalletWriter} from "./vault.js";
import {directReference, isLockedTo, openMint} from "./wallet.js";
import {findDirectRecipient, sameDirectRecipient} from "./direct-cashu.js";
import {eligibleProofs, requireFreeSwap} from "./internal-policy.js";

const all = (states, expected, count) => states.length === count && states.every(({state}) => state === expected);
const decoder = new TextDecoder();

function freeze(outputs) {
    return outputs.map(({blindedMessage, blindingFactor, secret}) => ({
        blindedMessage: stored(blindedMessage), blindingFactor: blindingFactor.toString(16), secret: encode(secret),
    }));
}

function thaw(outputs) {
    return outputs.map(output => new OutputData(forSdk(output.blindedMessage),
        BigInt("0x"+output.blindingFactor), decode(output.secret)));
}

function validateRecipient(recipient, mint) {
    if (recipient === undefined) return;
    if (!recipient || Object.keys(recipient).length !== 2 ||
        !Object.hasOwn(recipient, "mint") || !Object.hasOwn(recipient, "spendingKey") ||
        ![mint, mint + "/"].includes(recipient.mint) ||
        typeof recipient.spendingKey !== "string" || !/^(02|03)[0-9a-f]{64}$/.test(recipient.spendingKey)) {
        throw new Error("Use a recipient lock bound to the configured mint.");
    }
    try {
        secp256k1.Point.fromHex(recipient.spendingKey);
    } catch {
        throw new Error("The recipient spending key is invalid.");
    }
    return {mint, spendingKey:recipient.spendingKey};
}

function validateDirect(direct) {
    if (direct === undefined) return;
    const fields = ["address", "requestId", "spendingKey", "transportKey"];
    if (!direct || Object.keys(direct).length !== fields.length ||
        !fields.every(field => Object.hasOwn(direct, field) && typeof direct[field] === "string") ||
        !direct.address || direct.address.length > 254 || /[\s\u0000-\u001f\u007f]/.test(direct.address) ||
        !direct.requestId || direct.requestId.length > 128 || /[\u0000-\u001f\u007f]/.test(direct.requestId) ||
        !/^[0-9a-f]{64}$/.test(direct.transportKey)) {
        throw new Error("The direct Cashu destination is invalid.");
    }
    try {
        secp256k1.Point.fromHex("02" + direct.transportKey);
    } catch {
        throw new Error("The recipient transport key is invalid.");
    }
    return Object.freeze(Object.fromEntries(fields.map(field => [field, direct[field]])));
}

function savedRecipient(saved, mint) {
    const recipient = validateRecipient(saved.recipient, mint);
    const direct = validateDirect(saved.direct);
    if (direct && direct.spendingKey !== recipient?.spendingKey) {
        throw new Error("The delivery destination does not match the recipient lock.");
    }
    return recipient;
}

function requireSendOutputs(secrets, recipient) {
    const matches = recipient
        ? secret => isLockedTo(secret, recipient.spendingKey)
        : secret => /^[0-9a-f]{64}$/i.test(secret);
    if (!secrets.length || !secrets.every(matches)) {
        throw new Error("The send outputs do not match the reviewed recipient lock.");
    }
}

function requireSendPlan(pending, mint) {
    const recipient = savedRecipient(pending, mint);
    requireSendOutputs(pending.send.map(output => decoder.decode(decode(output.secret))), recipient);
    if (pending.keep.length) {
        requireSendOutputs(pending.keep.map(output => decoder.decode(decode(output.secret))));
    }
}

// The caller validates the payment request, including its mint and delivery
// terms, before passing the direct destination. The lock-only form carries an
// explicit mint and can be used for a manual handoff without delivery metadata.
export async function reviewCashuSend(session, config, amount, destination) {
    if (!Number.isSafeInteger(amount) || amount < 1) throw new Error("Enter a positive whole-sat amount.");
    const {box, state} = await session.read();
    requireReconciled(state);
    if (state.pending) throw new Error("Resolve the pending wallet operation first.");
    if (box.mint !== config.mint) throw new Error("The wallet mint changed.");
    const direct = destination && Object.hasOwn(destination, "address") ? validateDirect(destination) : undefined;
    if (config.internalOnly && (!config.directCashu || !direct)) {
        throw new Error("Review a verified internal address.");
    }
    const recipient = validateRecipient(direct ? {mint:box.mint, spendingKey:direct.spendingKey} : destination, box.mint);
    const wallet = await openMint(box.mint);
    const send = recipient ? {type:"p2pk",options:{pubkey:recipient.spendingKey}} : {type:"random"};
    const available = config.internalOnly ? await eligibleProofs(wallet, state.proofs) : state.proofs;
    if (config.internalOnly && sum(available) < amount) throw new Error("Insufficient zero-rate proofs.");
    const preview = await wallet.prepareSwapToSend(amount, available, {},
        {send,keep:{type:"random"}});
    const pending = Object.freeze({kind:"send", id:crypto.randomUUID(), amount, fees:sats(preview.fees),
        ...(config.internalOnly && {internalOnly:true}),
        keysetId:preview.keysetId, inputs:preview.inputs.map(stored),
        send:freeze(preview.sendOutputs), keep:freeze(preview.keepOutputs),
        ...(recipient && {recipient:Object.freeze(recipient)}), ...(direct && {direct})});
    const combined = [...pending.send, ...pending.keep];
    if (!Number.isSafeInteger(pending.fees) || pending.fees < 0 ||
        sum(pending.send.map(output => output.blindedMessage)) !== amount ||
        sum(combined.map(output => output.blindedMessage)) + pending.fees !== sum(pending.inputs) ||
        new Set(combined.map(output => output.blindedMessage.B_)).size !== combined.length) {
        throw new Error("The mint could not prepare an exact Cashu send.");
    }
    requireSendPlan(pending, box.mint);
    const recipientFee = direct ? sats(wallet.getFeesForKeyset(preview.sendOutputs.length, preview.keysetId)) : undefined;
    if (config.internalOnly) {
        if (recipientFee !== 0) throw new Error("The recipient would have to pay a fee.");
        await requireFreeSwap(wallet, pending);
    }
    return {pending, vaultId:box.id, revision:box.revision, recipientFee};
}

export function confirmCashuSend(session, config, review, reserve) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        requireReconciled(state);
        if (state.pending || box.mint !== config.mint || box.id !== review.vaultId || box.revision !== review.revision) {
            throw new Error("The wallet changed. Review the send again.");
        }
        const pending = structuredClone(review.pending);
        requireSendPlan(pending, box.mint);
        if (Boolean(pending.internalOnly) !== Boolean(config.internalOnly) || (reserve && !pending.internalOnly)) {
            throw new Error("The internal payment policy changed.");
        }
        const wallet = await openMint(box.mint);
        if (sats(wallet.getFeesForProofs(pending.inputs)) !== pending.fees ||
            !all(await wallet.checkProofsStates(pending.inputs), "UNSPENT", pending.inputs.length)) {
            throw new Error("The selected proof states or fees changed.");
        }
        if (pending.internalOnly) {
            if (!config.directCashu || !pending.direct || review.recipientFee !== 0 ||
                sats(wallet.getFeesForKeyset(pending.send.length, pending.keysetId)) !== 0) {
                throw new Error("The zero-fee recipient terms changed.");
            }
            await requireFreeSwap(wallet,pending);
            const fresh = await findDirectRecipient(pending.direct.address,config);
            if (!sameDirectRecipient({...pending.direct,mint:box.mint},fresh)) {
                throw new Error("The internal route changed. Review a new transfer.");
            }
        }
        // Authorize after all network reads, under the same writer as Send.
        // Reservation, single-use decision and blinded plan share one commit.
        const next = {...(reserve ? reserve({box,state,pending}) : state), pending};
        const saved = await session.commit(box,next);
        return submit(session,saved,next,wallet);
    });
}

function planFor(pending) {
    return {
        amount:Amount.from(pending.amount), fees:Amount.from(pending.fees), keysetId:pending.keysetId,
        inputs:pending.inputs.map(forSdk), keepOutputs:thaw(pending.keep), sendOutputs:thaw(pending.send),
    };
}

async function submit(session,box,state,wallet) {
    try {
        const result = await wallet.completeSwap(planFor(state.pending));
        return await commitHandoff(session,box,state,wallet,result.keep,result.send);
    } catch {
        return {kind:"pending"};
    }
}

async function commitHandoff(session,box,state,wallet,keep,send) {
    const {pending} = state;
    const plan = planFor(pending);
    const keyset = await wallet.keyChain.ensureKeysetKeys(pending.keysetId);
    for (const [proofs, outputs] of [[keep,plan.keepOutputs],[send,plan.sendOutputs]]) {
        const expected = new Map(outputs.map(output => [decoder.decode(output.secret),sats(output.blindedMessage.amount)]));
        if (proofs.length !== outputs.length || expected.size !== proofs.length) throw new Error("Incomplete send outputs.");
        for (const proof of proofs) {
            if (proof.id !== pending.keysetId || sats(proof.amount) !== expected.get(proof.secret) ||
                !proof.dleq || !hasValidDleq(proof,keyset)) throw new Error("Invalid send output.");
            expected.delete(proof.secret);
        }
    }
    const allProofs = [...keep,...send];
    const states = await wallet.checkProofsStates([...pending.inputs,...allProofs]);
    if (!all(states.slice(0,pending.inputs.length),"SPENT",pending.inputs.length) ||
        !all(states.slice(pending.inputs.length),"UNSPENT",allProofs.length)) return {kind:"pending"};
    const used = new Set(pending.inputs.map(proof => proof.secret));
    const remaining = state.proofs.filter(proof => !used.has(proof.secret));
    if (state.proofs.length - remaining.length !== pending.inputs.length ||
        new Set([...remaining,...allProofs].map(proof => proof.secret)).size !== remaining.length + allProofs.length) {
        return {kind:"pending"};
    }
    const handoff = {id:pending.id, amount:pending.amount, proofs:send.map(stored),
        ...(pending.recipient && {recipient:pending.recipient}), ...(pending.direct && {direct:pending.direct})};
    const entry = {direction:"sent", type:"cashu", at:Date.now(), amount:pending.amount, fee:pending.fees,
        ...(pending.direct && {direct:true, operation:pending.id,reference:await directReference(box.mint,send)})};
    await session.commit(box,{...state,pending:null,proofs:[...remaining,...keep.map(stored)],
        outbox:[...(state.outbox ?? []),handoff],activity:[...(state.activity ?? []),entry]});
    return {kind:"ready",id:handoff.id, ...(handoff.direct && {
        handoff:{id:handoff.id, amount:handoff.amount, direct:handoff.direct},
    })};
}

export function recoverCashuSend(session,config,retry = false) {
    return withWalletWriter(async () => {
        const {box,state} = await session.read();
        const {pending} = state;
        if (pending?.kind !== "send") return {kind:"empty"};
        try {
            if (box.mint !== config.mint) return {kind:"pending"};
            requireSendPlan(pending, box.mint);
            const wallet = await openMint(box.mint);
            const plan = planFor(pending);
            const outputs = [...plan.keepOutputs,...plan.sendOutputs];
            const inputsState = await wallet.checkProofsStates(plan.inputs);
            const result = await wallet.mint.restore({outputs:outputs.map(output => output.blindedMessage)});
            if (result.outputs.length !== result.signatures.length) return {kind:"pending"};
            if (!result.outputs.length && all(inputsState,"UNSPENT",plan.inputs.length)) {
                if (pending.internalOnly || config.internalOnly) return {kind:"pending"};
                return retry ? submit(session,box,state,wallet) : {kind:"retry"};
            }
            if (!all(inputsState,"SPENT",plan.inputs.length) || result.outputs.length !== outputs.length) {
                return {kind:"pending"};
            }
            const expected = new Map(outputs.map((output,index) => [output.blindedMessage.B_,[output,index]]));
            const keyset = await wallet.keyChain.ensureKeysetKeys(pending.keysetId);
            const recovered = new Array(outputs.length);
            for (const [i,entry] of result.outputs.entries()) {
                const [output,index] = expected.get(entry.B_) ?? [];
                const sig = result.signatures[i];
                if (!output || !sig?.dleq || entry.id !== output.blindedMessage.id || sig.id !== entry.id ||
                    sats(entry.amount) !== sats(output.blindedMessage.amount) || sats(sig.amount) !== sats(entry.amount)) return {kind:"pending"};
                recovered[index] = output.toProof(sig,keyset);
                expected.delete(entry.B_);
            }
            return await commitHandoff(session,box,state,wallet,recovered.slice(0,plan.keepOutputs.length),
                recovered.slice(plan.keepOutputs.length));
        } catch {
            return {kind:"pending"};
        }
    });
}

export async function readCashuHandoff(session,config,id) {
    const {box,state} = await session.read();
    requireReconciled(state);
    if (box.mint !== config.mint) throw new Error("The wallet mint changed.");
    const handoff = state.outbox?.find(item => item.id === id);
    if (!handoff) throw new Error("No saved token is available.");
    requireSendOutputs(handoff.proofs.map(proof => proof.secret), savedRecipient(handoff, box.mint));
    const wallet = await openMint(box.mint);
    if (!all(await wallet.checkProofsStates(handoff.proofs),"UNSPENT",handoff.proofs.length)) {
        throw new Error("The saved token has been used or has pending proofs.");
    }
    return getEncodedToken({mint:box.mint,unit:"sat",proofs:handoff.proofs.map(forSdk)});
}
