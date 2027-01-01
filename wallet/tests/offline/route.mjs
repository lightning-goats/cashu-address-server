// Test-only planning. No dispatch, fallback payment, invoice creation or grant.
import {reviewCashuSend} from "../../src/cashu-send.js";
import {findDirectRecipient, sameDirectRecipient} from "../../src/direct-cashu.js";
import {parseInvoice} from "../../src/spend.js";
import {requireReconciled} from "../../src/vault.js";

export async function choose(session,config,request) {
    const {state} = await session.read();
    requireReconciled(state);
    if (state.pending || request.submitted || request.uncertain) return {kind:"reconcile"};
    const {invoice,amount,address} = request;
    if (!Number.isSafeInteger(amount) || amount <= 0) throw new Error("Whole sats required");
    if (invoice !== undefined) {
        const payment = parseInvoice(invoice);
        if (payment.amount !== amount) throw new Error("Invoice amount mismatch");
        // Even a compatible address or a local invoice cannot change this
        // intent. Actual payment still requires a separately verified quote.
        return {kind:"invoice-review",payment};
    }
    if (request.zap || request.requiresInvoice) return {kind:"invoice-required"};
    if (request.method !== "address") throw new Error("The method requires an invoice");
    if (!config.directCashu) return {kind:"hold"};
    const recipient = await findDirectRecipient(address,config);
    if (!recipient) {
        // Missing HTTP data cannot itself prove non-enrollment or grant
        // approval. Both inputs here are independent test evidence.
        if (request.directAbsent !== true) return {kind:"hold"};
        const approval = request.external;
        if (approval?.address !== address || approval.amount !== amount ||
            !Number.isSafeInteger(approval.maximum) || approval.maximum < amount) {
            return {kind:"review-cost"};
        }
        return {kind:"external-quote-only",maximum:approval.maximum};
    }
    if (request.directAbsent) return {kind:"hold"};
    const {mint,...direct} = recipient;
    if (mint !== config.mint) return {kind:"hold"};
    const swap = await reviewCashuSend(session,config,amount,direct);
    if (swap.pending.fees !== 0 || swap.recipientFee !== 0) return {kind:"hold-fees"};
    return {kind:"direct",recipient,swap};
}

export async function recheck(session,config,request,previous) {
    const fresh = await choose(session,config,request);
    if (previous.kind !== "direct" || fresh.kind !== "direct" ||
        !sameDirectRecipient(previous.recipient,fresh.recipient) ||
        !sameDirectRecipient({...previous.swap.pending.direct,mint:config.mint},fresh.recipient) ||
        previous.swap.vaultId !== fresh.swap.vaultId ||
        previous.swap.revision !== fresh.swap.revision ||
        previous.swap.pending.keysetId !== fresh.swap.pending.keysetId ||
        previous.swap.pending.amount !== fresh.swap.pending.amount ||
        previous.swap.pending.fees !== 0 || previous.swap.recipientFee !== 0) {
        throw new Error("Review required before commitment");
    }
    // Keep the original blinded outputs. The vault writer still checks
    // the revision, selected proof states and sender fee at commitment.
    return previous.swap;
}
