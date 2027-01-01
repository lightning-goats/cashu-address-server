import {forSdk, sats, sdkQuote, stored, storedQuote, sum} from "./amounts.js";
import {hashToCurve, hasValidDleq, OutputData} from "@cashu/cashu-ts";
import {bech32, hex} from "@scure/base";
import {decode, encode, requireReconciled, withWalletWriter} from "./vault.js";
import {openMint, SameMintLightningError} from "./wallet.js";

const now = () => Math.floor(Date.now() / 1000);
const quoteId = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const sat = value => Number.isSafeInteger(value) && value >= 0;
const all = (states, expected, count) =>
    states.length === count && states.every(({state}) => state === expected);
const signatureKey = ({id, amount, C_}) => JSON.stringify([id, sats(amount), C_]);

export class SpendError extends Error {}

export function parseInvoice(input) {
    const text = input.trim().replace(/^lightning:/i, "");
    const invalid = () => new SpendError("Enter a mainnet BOLT11 invoice with a whole-sat amount.");
    try {
        // BOLT11 uses bech32 with seven timestamp words and 104 signature words.
        const {prefix, words} = bech32.decode(text, 4096);
        const match = /^lnbc([1-9][0-9]*)([munp]?)$/.exec(prefix);
        if (!match || words.length < 111) throw invalid();
        const scale = {"": 1000000000000n, m: 1000000000n, u: 1000000n, n: 1000n, p: 1n};
        const pico = BigInt(match[1]) * scale[match[2]];
        const amount = Number(pico / 10000n);
        if (pico % 10000n || !sat(amount) || !amount) throw invalid();
        const hashes = {};
        const end = words.length - 104;
        for (let i = 7; i < end;) {
            if (i + 3 > end) throw invalid();
            const length = words[i+1] * 32 + words[i+2];
            if (i + 3 + length > end) throw invalid();
            const field = words[i] === 1 ? "paymentHash" : words[i] === 23 ? "descriptionHash" : null;
            if (field) {
                if (hashes[field] || length !== 52) throw invalid();
                hashes[field] = hex.encode(bech32.fromWords(words.slice(i+3, i+3+length)));
            }
            i += 3 + length;
        }
        if (!hashes.paymentHash) throw invalid();
        return {request: text.toLowerCase(), amount, ...hashes};
    } catch {
        throw invalid();
    }
}

function quoteMatches(quote, wanted) {
    return quote.quote === wanted.quote && quote.request === wanted.request &&
        quote.amount === wanted.amount && quote.fee_reserve === wanted.fee_reserve &&
        quote.expiry === wanted.expiry && quote.unit === "sat";
}

export async function reviewSpend(session, config, invoice) {
    if (config.internalOnly) throw new SpendError("This wallet permits only zero-fee internal address payments.");
    const {box, state} = await session.read();
    requireReconciled(state);
    if (state.pending) throw new SpendError("Resolve the pending wallet operation first.");
    const payment = parseInvoice(invoice);
    if (state.paidInvoices?.includes(payment.paymentHash)) throw new SpendError("This invoice was already paid by this wallet.");
    const wallet = await openMint(config.mint);
    let quote;
    try {
        quote = storedQuote(await wallet.mint.createMeltQuoteBolt11({unit:"sat", request:payment.request}));
    } catch (error) {
        if (error instanceof SameMintLightningError) {
            throw new SpendError("This address needs a payment from a different Lightning wallet. Your balance is unchanged.");
        }
        throw error;
    }
    if (!quoteId.test(quote.quote) || quote.state !== "UNPAID" || quote.unit !== "sat" ||
        quote.request !== payment.request || quote.amount !== payment.amount ||
        !sat(quote.fee_reserve) || !sat(quote.expiry) || quote.expiry <= now() ||
        !sat(quote.amount + quote.fee_reserve)) {
        throw new SpendError("The mint did not return a valid quote for this invoice.");
    }
    const {send} = wallet.selectProofsToSend(state.proofs, quote.amount + quote.fee_reserve, true);
    const inputFee = sats(wallet.getFeesForProofs(send));
    const maximum = quote.amount + quote.fee_reserve + inputFee;
    if (!send.length || !sat(inputFee) || !sat(maximum) || !sat(sum(send)) || sum(send) < maximum) {
        throw new SpendError("The wallet cannot cover this invoice and its maximum fee.");
    }
    return {quote, paymentHash:payment.paymentHash, inputFee, maximum,
        inputs:send.map(p => p.secret), vaultId:box.id, revision:box.revision};
}

export function confirmSpend(session, config, review) {
    return withWalletWriter(async () => {
        if (config.internalOnly) throw new SpendError("This wallet permits only zero-fee internal address payments.");
        const {box, state} = await session.read();
        requireReconciled(state);
        if (state.pending || box.id !== review.vaultId || box.revision !== review.revision) {
            throw new SpendError("The wallet changed. Review a fresh quote.");
        }
        if (review.quote.expiry <= now() || state.paidInvoices?.includes(review.paymentHash)) {
            throw new SpendError("This quote expired or the invoice was already paid.");
        }
        const wallet = await openMint(config.mint);
        const status = storedQuote(await wallet.mint.checkMeltQuoteBolt11(review.quote.quote));
        if (status.state !== "UNPAID" || !quoteMatches(status, review.quote)) {
            throw new SpendError("The mint quote changed. Review a fresh quote.");
        }
        const selected = new Set(review.inputs);
        const inputs = state.proofs.filter(proof => selected.has(proof.secret));
        if (inputs.length !== review.inputs.length || sats(wallet.getFeesForProofs(inputs)) !== review.inputFee ||
            !all(await wallet.checkProofsStates(inputs), "UNSPENT", inputs.length)) {
            throw new SpendError("The selected proofs or fees changed. Review a fresh quote.");
        }
        const plan = await wallet.prepareMelt("bolt11", sdkQuote(review.quote), inputs, {}, {type:"random"});
        const pending = {
            kind:"melt", quote:review.quote, paymentHash:review.paymentHash, inputFee:review.inputFee,
            payload:{quote:review.quote.quote, inputs:inputs.map(({id, amount, secret, C}) => ({id, amount, secret, C})),
                outputs:plan.outputData.map(output => stored(output.blindedMessage))},
            change:plan.outputData.map(output => ({
                blindingFactor:output.blindingFactor.toString(16), secret:encode(output.secret),
            })),
        };
        const next = {...state, pending};
        const saved = await session.commit(box, next);
        return submit(session, saved, next, wallet);
    });
}

async function submit(session, box, state, wallet) {
    try {
        const {quote, inputs, outputs} = state.pending.payload;
        const status = storedQuote(await wallet.mint.meltBolt11({quote, inputs: inputs.map(forSdk), outputs: outputs.map(forSdk)}));
        return await reconcile(session, box, state, wallet, status);
    } catch {
        return {kind:"pending"};
    }
}

export function recoverSpend(session, config, retry = false) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        if (state.pending?.kind !== "melt") return {kind:"empty"};
        try {
            const wallet = await openMint(config.mint);
            const status = storedQuote(await wallet.mint.checkMeltQuoteBolt11(state.pending.quote.quote));
            return await reconcile(session, box, state, wallet, status, retry && !config.internalOnly);
        } catch {
            return {kind:"pending"};
        }
    });
}

// The issuer must attest its own current Unix time on this uncached quote
// response. A browser clock or a proxy-generated HTTP Date cannot authorize release.
async function expiredUnpaid(mint, quote) {
    const origin = new URL(mint);
    if (origin.protocol !== "https:" || origin.origin !== mint || !quoteId.test(quote.quote) ||
        !sat(quote.expiry) || quote.expiry === 0) return false;
    const url = new URL(`/v1/melt/quote/bolt11/${quote.quote}`, origin);
    const response = await fetch(url, {
        mode:"cors", credentials:"omit", redirect:"error", cache:"no-store",
        referrerPolicy:"no-referrer", signal:AbortSignal.timeout(12000),
    });
    const timestamp = response.headers.get("X-Cashu-Issuer-Time") ?? "";
    const cacheControl = response.headers.get("Cache-Control") ?? "";
    if (!response.ok || !cacheControl.split(",").some(value => value.trim().toLowerCase() === "no-store") ||
        !/^[1-9][0-9]{0,14}$/.test(timestamp) || Number(timestamp) <= quote.expiry) return false;
    const status = await response.json();
    return status.state === "UNPAID" && quoteMatches(status, quote) &&
        !status.payment_preimage && (status.change == null ||
            (Array.isArray(status.change) && status.change.length === 0));
}

export function releaseExpiredSpend(session, config, confirmation) {
    return withWalletWriter(async () => {
        const {box, state} = await session.read();
        const {pending} = state;
        if (confirmation?.quiescent !== true || confirmation.vaultId !== box.id ||
            confirmation.revision !== box.revision || box.mint !== config.mint ||
            pending?.kind !== "melt" || confirmation.quote !== pending.quote.quote ||
            pending.payload.quote !== pending.quote.quote) return {kind:"release-held"};
        try {
            const payment = parseInvoice(pending.quote.request);
            if (payment.paymentHash !== pending.paymentHash || payment.amount !== pending.quote.amount ||
                state.paidInvoices?.includes(payment.paymentHash)) return {kind:"release-held"};
            if (!await expiredUnpaid(box.mint, pending.quote)) return {kind:"expiry-unverified"};

            const {inputs, outputs} = pending.payload;
            const proofs = new Map(state.proofs.map(proof => [proof.secret, proof]));
            if (!inputs.length || inputs.some(input => {
                const proof = proofs.get(input.secret);
                return !proof || proof.id !== input.id || proof.amount !== input.amount || proof.C !== input.C;
            })) return {kind:"release-held"};
            const encoder = new TextEncoder();
            const ys = inputs.map(({secret}) => hashToCurve(encoder.encode(secret)).toHex(true));
            if (new Set(ys).size !== ys.length) return {kind:"release-held"};

            const wallet = await openMint(box.mint);
            for (let offset = 0; offset < ys.length; offset += 100) {
                const batch = new Set(ys.slice(offset, offset + 100));
                const {states} = await wallet.mint.check({Ys:[...batch]});
                if (!Array.isArray(states) || states.length !== batch.size ||
                    !states.every(item => item.state === "UNSPENT" && batch.delete(item.Y))) {
                    return {kind:"release-held"};
                }
            }
            if (!Array.isArray(outputs) || outputs.length !== pending.change.length) return {kind:"release-held"};
            if (outputs.length) {
                const restored = await wallet.mint.restore({outputs: outputs.map(forSdk)});
                if (!Array.isArray(restored.outputs) || !Array.isArray(restored.signatures) ||
                    restored.outputs.length || restored.signatures.length) return {kind:"release-held"};
            }
            await session.commit(box, {...state, pending:null});
            return {kind:"released"};
        } catch {
            return {kind:"release-held"};
        }
    });
}

async function reconcile(session, box, state, wallet, status, retry = false) {
    const {pending} = state;
    if (!quoteMatches(status, pending.quote) || status.state === "PENDING") return {kind:"pending"};
    const {inputs, outputs} = pending.payload;
    const inputsState = await wallet.checkProofsStates(inputs);
    if (status.state === "UNPAID") {
        if (status.expiry <= now() || !all(inputsState, "UNSPENT", inputs.length)) return {kind:"pending"};
        const restored = outputs.length ? await wallet.mint.restore({outputs: outputs.map(forSdk)}) : {outputs:[], signatures:[]};
        if (restored.outputs.length || restored.signatures.length) return {kind:"pending"};
        return retry ? submit(session, box, state, wallet) : {kind:"retry"};
    }
    if (status.state !== "PAID" || !all(inputsState, "SPENT", inputs.length) ||
        !/^[0-9a-f]{64}$/.test(status.payment_preimage ?? "") ||
        hex.encode(new Uint8Array(await crypto.subtle.digest("SHA-256", hex.decode(status.payment_preimage)))) !== pending.paymentHash) {
        return {kind:"pending"};
    }
    const change = await restoredChange(wallet, pending, status.change ?? []);
    const networkFee = sum(inputs) - pending.quote.amount - pending.inputFee - sum(change);
    if (!sat(networkFee) || networkFee > pending.quote.fee_reserve ||
        !all(await wallet.checkProofsStates(change), "UNSPENT", change.length)) return {kind:"pending"};
    const used = new Set(inputs.map(proof => proof.secret));
    const keep = state.proofs.filter(proof => !used.has(proof.secret));
    if (state.proofs.length - keep.length !== inputs.length ||
        new Set([...keep, ...change].map(proof => proof.secret)).size !== keep.length + change.length) {
        return {kind:"pending"};
    }
    const entry = {direction:"sent", type:"lightning", at:Date.now(),
        amount:pending.quote.amount, fee:pending.inputFee + networkFee};
    await session.commit(box, {...state, pending:null, proofs:[...keep, ...change],
        activity:[...(state.activity ?? []), entry],
        paidInvoices:[...(state.paidInvoices ?? []), pending.paymentHash]});
    return {kind:"paid", amount:pending.quote.amount, inputFee:pending.inputFee, networkFee};
}

async function restoredChange(wallet, pending, signatures) {
    const {outputs} = pending.payload;
    const result = outputs.length ? await wallet.mint.restore({outputs: outputs.map(forSdk)}) : {outputs:[], signatures:[]};
    if (result.outputs.length !== signatures.length || result.signatures.length !== signatures.length ||
        signatures.length > outputs.length) throw new Error("The mint returned incomplete melt change.");
    const recovered = new Map(result.outputs.map((output,i) => [output.B_, [output, result.signatures[i]]]));
    if (recovered.size !== signatures.length) throw new Error("Repeated melt change outputs.");
    const proofs = [];
    for (const [index, settled] of signatures.entries()) {
        const blank = outputs[index];
        const [output, signature] = recovered.get(blank.B_) ?? [];
        if (!signature?.dleq || signatureKey(signature) !== signatureKey(settled) ||
            output.id !== blank.id || sats(output.amount) !== blank.amount || signature.id !== blank.id ||
            !sats(signature.amount)) {
            throw new Error("Mint change differs from the confirmed melt.");
        }
        const keyset = await wallet.keyChain.ensureKeysetKeys(blank.id);
        const saved = pending.change[index];
        const proof = new OutputData(forSdk(blank), BigInt("0x"+saved.blindingFactor), decode(saved.secret)).toProof(signature, keyset);
        if (!proof.dleq || !hasValidDleq(proof,keyset)) throw new Error("Invalid melt change DLEQ.");
        proofs.push(stored(proof));
    }
    return proofs;
}
