import {requireReconciled, withWalletWriter} from "./vault.js";
import {openMint, publicKey, internalBalance} from "./wallet.js";
import {reviewCashuSend, confirmCashuSend, recoverCashuSend} from "./cashu-send.js";
import {findDirectRecipient, sameDirectRecipient} from "./direct-cashu.js";
import {deliverDirectCashu} from "./direct-delivery.js";
import {AccessError, requireAccess as require, validateCall} from "./agent-tools.js";

const principalId = /^[0-9a-f]{64}$/;
const inTime = expires => Number.isSafeInteger(expires) && Date.now() < expires;
const nowPlus = seconds => Date.now() + seconds * 1000;
const matching = (a,b) => Boolean(a && b && sameDirectRecipient(a,b));
const findEntry = (state,id) => (state.activity ?? []).find(e => e.direct && e.operation === id);
const assertWallet = (box,config) => require(box.owner === config.owner && box.mint === config.mint &&
    config.directCashu === true && config.internalOnly === true, "unavailable");

// A domain-separated commitment to this exact vault. The operator can pin
// the wallet without giving the resource a key, account name or vault ID.
export async function walletBinding(box) {
    const value = new TextEncoder().encode(JSON.stringify(["cas-private-mcp-link-v1",box.id,box.owner,box.mint]));
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256",value));
    return Array.from(digest, byte => byte.toString(16).padStart(2,"0")).join("");
}

// These are local operator actions. They are deliberately absent from tools/list.
export function connectReader(session,config,principal,connected) {
    return withWalletWriter(async () => {
        const {box,state} = await session.read();
        assertWallet(box,config);
        requireReconciled(state);
        require(connected() && typeof principal === "string" && principalId.test(principal));
        const current = state.agentAccess;
        if (inTime(current?.expires)) {
            // Reopen the same reader without extending any deadlines. Keeping
            // the revision stable is essential for an already reviewed quote.
            require(current.principal === principal && current.wallet === box.id && current.link);
            return current;
        }
        const agentAccess = {principal,expires:nowPlus(3600),wallet:box.id,link:crypto.randomUUID()};
        await session.commit(box,{...state,agentAccess});
        return agentAccess;
    });
}

export function authorizeReturn(session,config,principal,verified,expires) {
    return withWalletWriter(async () => {
        const {box,state} = await session.read();
        assertWallet(box,config);
        requireReconciled(state);
        const a = state.agentAccess;
        require(a && a.wallet === box.id && a.principal === principal && inTime(a.expires));
        require(!a.grant && !state.pending && expires <= a.expires && expires <= nowPlus(300));
        const recipient = await findDirectRecipient(verified.address,config);
        require(matching(verified,recipient) && inTime(expires));
        require(recipient.spendingKey.slice(2) !== publicKey(state.spending).slice(2) &&
            recipient.transportKey !== publicKey(state.transport).slice(2));
        const grant = {id:crypto.randomUUID(), expires, recipient, amount:1, fee:0};
        await session.commit(box,{...state,agentAccess:{...a, grant}});
    });
}

export function revokeAgent(session,principal,disconnect=false) {
    return withWalletWriter(async () => {
        const {box,state} = await session.read();
        const a = state.agentAccess;
        require(a && a.wallet === box.id && a.principal === principal);
        // Retain the terminal decision and the reservation. A relink always
        // starts with zero authority and requires a fresh local approval.
        const agentAccess = disconnect ? undefined : {...a, grant:{revoked:true}};
        await session.commit(box,{...state,agentAccess});
    });
}

function visible(entry) {
    return {operation_id:entry.operation, direction:entry.direction, amount_sat:entry.amount,
        fee_sat:entry.fee, at_ms:entry.at, method:"direct_cashu",
        ...(entry.reference && {receipt_reference:entry.reference})};
}

function grantFor(access) {
    const g = access.grant;
    require(g && !g.revoked && g.amount === 1 && g.fee === 0 && inTime(g.expires));
    return g;
}

function checkQuote(g,quote,access,box) {
    require(quote && quote.grant === g.id && quote.link === access.link &&
        quote.review.vaultId === box.id && quote.review.revision === box.revision &&
        quote.review.pending.id === quote.operation && quote.review.pending.amount === 1 &&
        quote.review.pending.fees === 0 && quote.review.recipientFee === 0 &&
        matching(g.recipient,{...quote.review.pending.direct,mint:box.mint}) &&
        inTime(quote.expires) && quote.expires <= g.expires, "review_required");
}

// Share the same snapshot and quote rules with the local approval panel.
// A stale quote can't be replaced by changing the request ID.
export function returnAllowance({box,state},enabled) {
    const a = state.agentAccess;
    const g = a?.grant;
    if (!enabled || !g) return "read_only";
    if (g.revoked) return "revoked";
    if (g.used) return "used";
    if (!inTime(a.expires) || !inTime(g.expires)) return "expired";
    try {
        grantFor(a);
        if (g.quote) checkQuote(g,g.quote,a,box);
    } catch { return "stale_review"; }
    if (state.pending || state.restoreCheck) return "reconcile";
    return g.quote ? "reviewed" : "ready";
}

function presented(g,quote) {
    return {operation_id:quote.operation,address:g.recipient.address,method:"direct_cashu",
        amount_sat:1,debit_sat:1,expected_credit_sat:1,fee_sat:0,
        expires_at_ms:quote.expires,status:"reviewed"};
}

function checkAccess({box,state},channel) {
    const {config,auth,connected} = channel;
    require(connected(), "unavailable");
    assertWallet(box,config);
    require(!state.restoreCheck, "unavailable");
    const a = state.agentAccess;
    require(a && a.principal === auth.principal && a.wallet === box.id && a.link === channel.link &&
        inTime(auth.expires) && inTime(a.expires));
    return a;
}

async function prepare(channel,args) {
    const {session,config} = channel;
    return withWalletWriter(async () => {
        const snapshot = await session.read();
        const {box,state} = snapshot;
        const access = checkAccess(snapshot,channel);
        const g = grantFor(access);
        require(!g.used && g.recipient.address === args.address && args.amount_sat === g.amount);
        require(!state.pending, "reconcile");
        if (g.quote) {
            require(g.quote.request === args.request_id);
            checkQuote(g,g.quote,access,box);
            return presented(g,g.quote);
        }
        const fresh = await findDirectRecipient(args.address,config);
        require(matching(g.recipient,fresh),"review_required");
        const {mint,...destination} = fresh;
        require(mint === box.mint);
        const review = await reviewCashuSend(session,config,1,destination);
        require(review.revision === box.revision && review.vaultId === box.id && review.pending.internalOnly);
        review.revision++;
        const quote = {request:args.request_id,link:access.link,grant:g.id,
            operation:review.pending.id,expires:Math.min(nowPlus(60),g.expires),review};
        checkAccess(snapshot,channel);
        checkQuote(g,quote,access,{...box,revision:review.revision});
        const agentAccess = {...access,grant:{...g,quote}};
        await session.commit(box,{...state,agentAccess});
        return presented(g,quote);
    });
}

async function status(channel,snapshot,id) {
    const {state,box} = snapshot;
    const access = checkAccess(snapshot,channel);
    const result = {operation_id:id,method:"direct_cashu"};
    const grant = access.grant;
    if (grant?.quote?.operation === id) {
        checkQuote(grantFor(access),grant.quote,access,box);
        return presented(grant,grant.quote);
    }
    if (state.pending?.kind === "send" && state.pending.id === id && state.pending.direct) {
        return {...result,status:"reserved",amount_sat:state.pending.amount,fee_sat:state.pending.fees};
    }
    const entry = findEntry(state,id);
    require(entry?.direction === "sent","unknown_operation");
    const handoff = state.outbox?.find(h => h.id === id && h.direct);
    require(handoff?.proofs?.length,"unavailable");
    const wallet = await openMint(channel.config.mint);
    const states = await wallet.checkProofsStates(handoff.proofs);
    require(states.length === handoff.proofs.length,"unavailable");
    const progress = states.every(p => p.state === "SPENT") ? "redeemed"
        : !states.every(p => p.state === "UNSPENT") ? "reconcile"
        : handoff.delivered ? "pending_collection" : "pending_delivery";
    return {...visible(entry),status:progress};
}

async function execute(channel,id) {
    const {session,config} = channel;
    const snapshot = await session.read();
    const access = checkAccess(snapshot,channel);
    const g = grantFor(access);
    if (g.used) {
        require(g.used === id);
        // A retry only observes/restores the same reservation or replays its
        // already encrypted gift. It never requests another mint swap.
        if (snapshot.state.pending?.id === id) await recoverCashuSend(session,config,false);
    } else {
        require(g.quote?.operation === id);
        checkQuote(g,g.quote,access,snapshot.box);
        await confirmCashuSend(session,config,g.quote.review, ({box,state,pending}) => {
            const a = checkAccess({box,state},channel);
            const current = grantFor(a);
            checkQuote(current,current.quote,a,box);
            require(current.id === g.id && !current.used && current.quote.operation === id &&
                pending.id === id && pending.amount === 1 && pending.fees === 0);
            return {...state,agentAccess:{...a,grant:{...current,quote:undefined,used:id}}};
        });
    }
    const after = await session.read();
    const live = grantFor(checkAccess(after,channel));
    require(live.used === id);
    const h = after.state.outbox?.find(o => o.id === id && o.direct);
    if (h && !h.delivered) {
        try { await deliverDirectCashu(session,config,id); } catch { /* Status reports the durable stage. */ }
    }
    return status(channel,await session.read(),id);
}

export async function walletCall(channel,name,args) {
    const {session,config,auth} = channel;
    try {
        require(session && channel.connected(),"unavailable");
        validateCall(name,args,auth.scopes);
        const snapshot = await session.read();
        const {state} = snapshot;
        const a = checkAccess(snapshot,channel);
        let value;
        switch (name) {
            case "wallet_info": {
                const allowance = returnAllowance(snapshot,auth.scopes.includes("wallet:execute"));
                value = {unit:"sat",method:"direct_cashu",internal_only:true,maximum_fee_sat:0,
                    allowance,remaining_sat:["ready","reviewed"].includes(allowance) ? 1 : 0};
                break;
            }
            case "wallet_balance": value = await internalBalance(state,config); break;
            case "wallet_history":
                value = {entries:(state.activity ?? []).filter(e => e.direct && e.operation)
                    .slice(-20).reverse().map(visible)};
                break;
            case "wallet_receipt": {
                const e = findEntry(state,args.operation_id);
                require(e?.direction === "received","unknown_operation");
                value = {...visible(e),status:"credited"};
                break;
            }
            case "payment_status": value = await status(channel,snapshot,args.operation_id); break;
            case "prepare_payment": value = await prepare(channel,args); break;
            case "execute_payment": value = await execute(channel,args.operation_id); break;
            default: throw new AccessError("denied");
        }
        // Recheck the link after network waits. Avoid leaking stale read results
        // or a balance computed while a different writer reserved the inputs.
        const latest = await session.read();
        require(checkAccess(latest,channel).link === a.link && (name === "prepare_payment" ||
            name === "execute_payment" || latest.box.revision === snapshot.box.revision),"unavailable");
        return value;
    } catch (error) {
        if (error instanceof AccessError) throw error;
        throw new AccessError(name === "execute_payment" ? "reconcile" : "unavailable");
    }
}
