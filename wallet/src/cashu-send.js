import {getEncodedTokenV4, hasValidDleq, OutputData} from "@cashu/cashu-ts";
import {secp256k1} from "@noble/curves/secp256k1.js";
import {decode, encode, requireReconciled, withWalletWriter} from "./vault.js";
import {isLockedTo, openMint} from "./wallet.js";

const sum = proofs => proofs.reduce((total, proof) => total + proof.amount, 0);
const all = (states, expected, count) => states.length === count && states.every(({state}) => state === expected);
const decoder = new TextDecoder();

function freeze(outputs) {
    return outputs.map(({blindedMessage, blindingFactor, secret}) => ({
        blindedMessage, blindingFactor: blindingFactor.toString(16), secret: encode(secret),
    }));
}

function thaw(outputs) {
    return outputs.map(output => new OutputData(output.blindedMessage,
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

function requireSendOutputs(secrets, recipient) {
    const matches = recipient
        ? secret => isLockedTo(secret, recipient.spendingKey)
        : secret => /^[0-9a-f]{64}$/i.test(secret);
    if (!secrets.length || !secrets.every(matches)) {
        throw new Error("The send outputs do not match the reviewed recipient lock.");
    }
}

function requireSendPlan(pending, mint) {
    const recipient = validateRecipient(pending.recipient, mint);
    requireSendOutputs(pending.send.map(output => decoder.decode(decode(output.secret))), recipient);
    if (pending.keep.length) {
        requireSendOutputs(pending.keep.map(output => decoder.decode(decode(output.secret))));
    }
}

// The caller validates the payment request and its delivery terms. This core
// accepts only its parsed mint and single compressed P2PK spending key.
export async function reviewCashuSend(session, config, amount, lock) {
    if (!Number.isSafeInteger(amount) || amount < 1) throw new Error("Enter a positive whole-sat amount.");
    const {box, state} = await session.read();
    requireReconciled(state);
    if (state.pending) throw new Error("Resolve the pending wallet operation first.");
    const recipient = validateRecipient(lock, box.mint);
    if (box.mint !== config.mint) throw new Error("The wallet mint changed.");
    const wallet = await openMint(box.mint);
    const send = recipient ? {type:"p2pk",options:{pubkey:recipient.spendingKey}} : {type:"random"};
    const preview = await wallet.prepareSwapToSend(amount, state.proofs, {},
        {send,keep:{type:"random"}});
    const pending = {kind:"send", id:crypto.randomUUID(), amount, fees:preview.fees,
        keysetId:preview.keysetId, inputs:preview.inputs,
        send:freeze(preview.sendOutputs), keep:freeze(preview.keepOutputs), ...(recipient && {recipient})};
    const combined = [...pending.send, ...pending.keep];
    if (!Number.isSafeInteger(pending.fees) || pending.fees < 0 ||
        sum(pending.send.map(output => output.blindedMessage)) !== amount ||
        sum(combined.map(output => output.blindedMessage)) + pending.fees !== sum(pending.inputs) ||
        new Set(combined.map(output => output.blindedMessage.B_)).size !== combined.length) {
        throw new Error("The mint could not prepare an exact Cashu send.");
    }
    requireSendPlan(pending, box.mint);
    return {pending, vaultId:box.id, revision:box.revision};
}

export function confirmCashuSend(session, config, review) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        requireReconciled(state);
        if (state.pending || box.mint !== config.mint || box.id !== review.vaultId || box.revision !== review.revision) {
            throw new Error("The wallet changed. Review the send again.");
        }
        const pending = structuredClone(review.pending);
        requireSendPlan(pending, box.mint);
        const wallet = await openMint(box.mint);
        if (wallet.getFeesForProofs(pending.inputs) !== pending.fees ||
            !all(await wallet.checkProofsStates(pending.inputs), "UNSPENT", pending.inputs.length)) {
            throw new Error("The selected proof states or fees changed.");
        }
        const next = {...state,pending};
        const saved = await session.commit(box,next);
        return submit(session,saved,next,wallet);
    });
}

function planFor(pending) {
    return {
        amount:pending.amount, fees:pending.fees, keysetId:pending.keysetId,
        inputs:structuredClone(pending.inputs), keepOutputs:thaw(pending.keep), sendOutputs:thaw(pending.send),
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
        const expected = new Map(outputs.map(output => [decoder.decode(output.secret),output.blindedMessage.amount]));
        if (proofs.length !== outputs.length || expected.size !== proofs.length) throw new Error("Incomplete send outputs.");
        for (const proof of proofs) {
            if (proof.id !== pending.keysetId || proof.amount !== expected.get(proof.secret) ||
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
    const handoff = {id:pending.id, amount:pending.amount, proofs:send,
        ...(pending.recipient && {recipient:pending.recipient})};
    const entry = {direction:"sent", type:"cashu", at:Date.now(), amount:pending.amount, fee:pending.fees};
    await session.commit(box,{...state,pending:null,proofs:[...remaining,...keep],
        outbox:[...(state.outbox ?? []),handoff],activity:[...(state.activity ?? []),entry]});
    return {kind:"ready",id:handoff.id};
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
                    entry.amount !== output.blindedMessage.amount || sig.amount !== entry.amount) return {kind:"pending"};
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
    requireSendOutputs(handoff.proofs.map(proof => proof.secret), validateRecipient(handoff.recipient, box.mint));
    const wallet = await openMint(box.mint);
    if (!all(await wallet.checkProofsStates(handoff.proofs),"UNSPENT",handoff.proofs.length)) {
        throw new Error("The saved token has been used or has pending proofs.");
    }
    return getEncodedTokenV4({mint:box.mint,unit:"sat",proofs:handoff.proofs});
}
