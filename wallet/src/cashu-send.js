import {getEncodedTokenV4, hasValidDleq, OutputData} from "@cashu/cashu-ts";
import {decode, encode, requireReconciled, withWalletWriter} from "./vault.js";
import {openMint} from "./wallet.js";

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

export async function reviewCashuSend(session, config, amount) {
    if (!Number.isSafeInteger(amount) || amount < 1) throw new Error("Enter a positive whole-sat amount.");
    const {box, state} = await session.read();
    requireReconciled(state);
    if (state.pending) throw new Error("Resolve the pending wallet operation first.");
    const wallet = await openMint(config.mint);
    const preview = await wallet.prepareSwapToSend(amount, state.proofs, {},
        {send:{type:"random"},keep:{type:"random"}});
    const pending = {kind:"send", id:crypto.randomUUID(), amount, fees:preview.fees,
        keysetId:preview.keysetId, inputs:preview.inputs,
        send:freeze(preview.sendOutputs), keep:freeze(preview.keepOutputs)};
    const combined = [...pending.send, ...pending.keep];
    if (!Number.isSafeInteger(pending.fees) || pending.fees < 0 ||
        sum(pending.send.map(output => output.blindedMessage)) !== amount ||
        sum(combined.map(output => output.blindedMessage)) + pending.fees !== sum(pending.inputs) ||
        new Set(combined.map(output => output.blindedMessage.B_)).size !== combined.length) {
        throw new Error("The mint could not prepare an exact bearer send.");
    }
    return {pending, vaultId:box.id, revision:box.revision};
}

export function confirmCashuSend(session, config, review) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        requireReconciled(state);
        if (state.pending || box.id !== review.vaultId || box.revision !== review.revision) {
            throw new Error("The wallet changed. Review the send again.");
        }
        const wallet = await openMint(config.mint);
        const {pending} = review;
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
    const handoff = {id:pending.id, amount:pending.amount, proofs:send};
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
            const wallet = await openMint(config.mint);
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
            return commitHandoff(session,box,state,wallet,recovered.slice(0,plan.keepOutputs.length),
                recovered.slice(plan.keepOutputs.length));
        } catch {
            return {kind:"pending"};
        }
    });
}

export async function readCashuHandoff(session,config,id) {
    const {state} = await session.read();
    requireReconciled(state);
    const handoff = state.outbox?.find(item => item.id === id);
    if (!handoff) throw new Error("No saved token is available.");
    const wallet = await openMint(config.mint);
    if (!all(await wallet.checkProofsStates(handoff.proofs),"UNSPENT",handoff.proofs.length)) {
        throw new Error("The saved token has been used or has pending proofs.");
    }
    return getEncodedTokenV4({mint:config.mint,unit:"sat",proofs:handoff.proofs});
}
