// Apply only to explicitly internal sends and their direct (non-invoice) claims.
// The SDK defaults missing fee data to zero. Require an actual rate on the wire.
export async function classifyInternal(wallet, proofs) {
    const {keysets} = await wallet.mint.getKeySets();
    if (!Array.isArray(keysets) || new Set(keysets.map(k => k.id)).size !== keysets.length) {
        throw new Error("The mint did not confirm unique keysets.");
    }
    const active = keysets.filter(k => k.unit === "sat" && k.active === true);
    const allowed = new Set(keysets.filter(k => k.unit === "sat" && k.input_fee_ppk === 0 &&
        typeof k.id === "string" && k.id.length > 0).map(k => k.id));
    // The pilot can still read a positive-rate wallet. Never present its
    // principal as a zero-rate balance or implicitly sponsor a conversion.
    if (active.length !== 1 || !allowed.has(active[0].id)) return {eligible:[]};
    return {eligible:proofs.filter(p => allowed.has(p.id)), output:active[0].id};
}

export async function eligibleProofs(wallet, proofs, outputId) {
    const {output, eligible} = await classifyInternal(wallet, proofs);
    if (!output || (outputId !== undefined && output !== outputId)) {
        throw new Error("An active zero-rate output keyset is required.");
    }
    return eligible;
}

export async function requireFreeSwap(wallet, pending) {
    if (pending.fees !== 0 || !pending.inputs.length ||
        (await eligibleProofs(wallet, pending.inputs, pending.keysetId)).length !== pending.inputs.length) {
        throw new Error("A zero-fee swap with eligible proofs is required.");
    }
}
