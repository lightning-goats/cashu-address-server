// Test-only binding to the reference wallet. No background wallet or second balance.
import {bech32,hex} from "@scure/base";
import {generateSecretKey, getPublicKey} from "nostr-tools/pure";
import {getEncodedToken} from "@cashu/cashu-ts";
import {forSdk, sum} from "../../../src/amounts.js";
import {confirmSpend, parseInvoice, recoverSpend, reviewSpend, SpendError} from "../../../src/spend.js";
import {requireReconciled, withWalletWriter} from "../../../src/vault.js";
import {balance, importToken, openMint, publicKey} from "../../../src/wallet.js";

export const methods = ["get_info","get_balance","make_invoice","lookup_invoice","list_transactions","pay_invoice"];
export const now = () => Math.floor(Date.now()/1000);
export const sha = async bytes => hex.encode(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)));
const hash = value => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const uint = value => Number.isSafeInteger(value) && value >= 0;
function msat(sats) {
    if (!uint(sats) || !uint(sats*1000)) throw new Error("amount out of range");
    return sats*1000;
}
export class Refusal extends Error {
    constructor(code) { super(code); this.code = code; }
}
function check(ok, code = "OTHER") { if (!ok) throw new Refusal(code); }
function fields(params, allowed) {
    check(params && Object.getPrototypeOf(params) === Object.prototype &&
        Object.keys(params).every(name => allowed.includes(name)));
}
export function grant(state, id) {
    const g = state.connections?.find(item => item.id === id);
    check(g && !g.revoked && now() < g.expires, "UNAUTHORIZED");
    return g;
}
function allowed(state, call) {
    requireReconciled(state);
    check(call.live() && call.expires > now(), "UNAUTHORIZED");
    const g = grant(state, call.id);
    check(g.channel === call.channel && g.client === call.client, "UNAUTHORIZED");
    check(methods.includes(call.method), "NOT_IMPLEMENTED");
    check(g.methods.includes(call.method),"RESTRICTED");
    return g;
}
export async function pair(session, {budget, expires, permissions = methods, channel = "app"}) {
    check(uint(budget) && uint(expires) && expires > now() && ["app","agent"].includes(channel));
    check(permissions.length && new Set(permissions).size === permissions.length &&
        permissions.every(method => methods.includes(method)));
    const client = generateSecretKey();
    const server = generateSecretKey();
    const record = {id:getPublicKey(server), client:getPublicKey(client), server:hex.encode(server),
        expires, budget, methods:permissions, channel, revoked:false};
    await withWalletWriter(async () => {
        const {box,state} = await session.read();
        requireReconciled(state);
        await session.commit(box,{...state, connections:[...state.connections ?? [],record]});
    });
    // Return the pairing key to the test client only. Never keep it in the service.
    return {id:record.id, secret:client, client:record.client};
}
function retire(g) {
    g.revoked = true;
    delete g.server;
}
export async function revoke(session, id) {
    await withWalletWriter(async () => {
        const {box,state} = await session.read();
        retire(grant(state,id));
        await session.commit(box,state);
    });
}
export function available(state) {
    if (state.restoreCheck) return 0;
    const p = state.pending;
    const held = p?.kind === "melt" ? p.payload.inputs : p?.kind === "send" ? p.inputs : [];
    return msat(balance(state)-sum(held));
}

function rows(state, owner) {
    const incoming = (state.bills ?? []).filter(item => item.owner === owner && item.terms)
        .map(({terms}) => ({...terms, state:terms.state === "pending" && now() >= terms.expires_at
            ? "expired" : terms.state}));
    const sent = (state.activity ?? []).filter(entry => entry.app?.owner === owner).map(entry => entry.app.terms);
    const pending = state.pending;
    if (pending?.app?.owner === owner) sent.push(pending.app.terms);
    return [...incoming,...sent].sort((a,b) => b.created_at-a.created_at ||
        a.payment_hash.localeCompare(b.payment_hash));
}

function list(state, owner, params) {
    fields(params,["from","until","limit","offset","type","unpaid"]);
    const {from=0, until=now(), limit=10, offset=0, type, unpaid=false} = params;
    check([from,until,limit,offset].every(uint) && until>=from && limit>0 && limit<=20 &&
        uint(offset+limit) && typeof unpaid === "boolean" && [undefined,"incoming","outgoing"].includes(type));
    const matches = rows(state,owner).filter(row => row.created_at >= from && row.created_at <= until &&
        (!type || type === row.type) && (unpaid || row.state === "settled"));
    return {transactions:matches.slice(offset,offset+limit), total_count:matches.length};
}
function lookup(state, owner, params) {
    fields(params,["payment_hash","invoice"]);
    check(params.invoice !== undefined || params.payment_hash !== undefined);
    check(params.payment_hash === undefined || hash(params.payment_hash));
    const record = rows(state,owner).find(row =>
        (params.payment_hash === undefined || params.payment_hash === row.payment_hash) &&
        (params.invoice === undefined || params.invoice === row.invoice));
    check(record,"NOT_FOUND");
    return record;
}

async function make(session, call, rpc) {
    const p = call.params;
    fields(p,["amount","description","description_hash","expiry"]);
    check(uint(p.amount) && p.amount > 0 && p.amount%1000 === 0);
    check(p.expiry === undefined || p.expiry === 900,"NOT_IMPLEMENTED");
    check(p.description === undefined || typeof p.description === "string" && p.description.length <= 512);
    check(p.description_hash === undefined || hash(p.description_hash) && p.description === undefined);
    const digest = p.description_hash ?? await sha(new TextEncoder().encode(p.description ?? ""));
    return withWalletWriter(async () => {
        let {box,state} = await session.read();
        allowed(state,call);
        state.bills ??= [];
        let item = state.bills.find(entry => entry.owner === call.id && entry.id === call.event);
        if (item?.terms) return item.terms;
        if (!item) {
            item = {owner:call.id, id:call.event};
            state.bills.push(item);
            box = await session.commit(box,state);
        }
        // The same event is the idempotency key, including after response loss.
        allowed(state,call);
        const result = await rpc({op:"make",id:item.id,sats:p.amount/1000,hash:digest,
            recipient:publicKey(state.spending)});
        const parsed = parseInvoice(result.invoice);
        check(result.amount === p.amount && parsed.amount*1000 === p.amount &&
            parsed.paymentHash === result.payment_hash && parsed.descriptionHash === digest &&
            result.description_hash === digest && result.expires_at-result.created_at === 900,"INTERNAL");
        item.terms = {...result,type:"incoming",state:"pending",fees_paid:0};
        allowed(state,call);
        await session.commit(box,state);
        return item.terms;
    });
}

// Only the harness can settle a simulated incoming invoice. Its locked proofs
// must pass the normal recipient import, DLEQ and issuer state checks.
export async function collect(session, config, rpc, paymentHash) {
    const record = (await session.read()).state.bills.find(entry => entry.terms?.payment_hash === paymentHash);
    const proofs = await rpc({op:"issue",id:record.id});
    const receipt = await rpc({op:"test_evidence",id:record.id});
    check(receipt.payment_hash === paymentHash && receipt.amount === record.terms.amount &&
        hash(receipt.preimage) && await sha(hex.decode(receipt.preimage)) === paymentHash &&
        uint(receipt.paid_at) && receipt.paid_at >= record.terms.created_at, "INTERNAL");
    const encoded = getEncodedToken({mint:config.mint,unit:"sat",proofs:proofs.map(forSdk)});
    const result = await importToken({
        read: () => session.read(),
        commit: async (box,next) => {
            if (next.pending) {
                next.pending.bill = record.id;
                next.pending.evidence = receipt;
            }
            return session.commit(box,next);
        },
    },config,encoded,true);
    return result;
}

function budget(state, call, maximum) {
    const g = allowed(state,call);
    const spent = (state.activity ?? []).filter(item => item.app?.owner === call.id)
        .reduce((n,item) => n + msat(item.amount+item.fee),0);
    check(uint(spent) && msat(maximum) <= g.budget-spent,"QUOTA_EXCEEDED");
}

// Adapt only test sessions. Persist the principal with the standard pending
// melt and the verified result with the existing Activity update. Recovery
// may finish a previously committed payment even after its app was revoked.
export function sharedSession(session, config) {
    return {
        read: () => session.read(),
        async commit(box,next,guard) {
            const {state:previous} = await session.read();
            // A backup cannot attest revocation or budget changes since it
            // was taken. Retire every connection in the same write that
            // reconciles the backup. Keep the pending operation's principal
            // for owner recovery. Never substitute a new app for that owner.
            if (previous.restoreCheck) {
                for (const g of next.connections ?? []) retire(g);
            }
            const pending = previous.pending;
            if (pending?.kind === "melt" && pending.app && !next.pending) {
                const entry = next.activity?.at(-1);
                check(next.paidInvoices?.at(-1) === pending.paymentHash && entry?.type === "lightning" &&
                    entry.direction === "sent" && entry.amount === pending.quote.amount);
                // The UI discards the proof. Read the same settled quote again
                // before committing the private receipt, even on owner recovery.
                const wallet = await openMint(config.mint);
                const receipt = await wallet.mint.checkMeltQuoteBolt11(pending.quote.quote);
                check(receipt.quote === pending.quote.quote && receipt.request === pending.quote.request &&
                    receipt.state === "PAID" && hash(receipt.payment_preimage) &&
                    await sha(hex.decode(receipt.payment_preimage)) === pending.paymentHash,"INTERNAL");
                entry.app = {...pending.app, terms:{...pending.app.terms, state:"settled",
                    preimage:receipt.payment_preimage, fees_paid:msat(entry.fee), settled_at:now()}};
            }
            if (pending?.bill && !next.pending) {
                const term = next.bills.find(entry => entry.id === pending.bill).terms;
                const receipt = next.activity.at(-1);
                check(term.state === "pending" && receipt.type === "lightning" &&
                    receipt.direction === "received" && msat(receipt.amount+receipt.fee) === term.amount);
                const proof = pending.evidence;
                check(proof.payment_hash === term.payment_hash && proof.amount === term.amount &&
                    await sha(hex.decode(proof.preimage)) === term.payment_hash,"INTERNAL");
                term.fees_paid = msat(receipt.fee);
                term.preimage = proof.preimage;
                term.state = "settled";
                term.settled_at = proof.paid_at;
            }
            guard?.(previous);
            return session.commit(box,next);
        },
    };
}

function spendingSession(session, call, review) {
    return {
        read: () => session.read(),
        async commit(box,next) {
            if (next.pending?.kind === "melt") {
                const payment = parseInvoice(call.params.invoice);
                const plan = next.pending;
                check(payment.paymentHash === plan.paymentHash && payment.request === plan.quote.request &&
                    payment.amount === plan.quote.amount && plan.quote.amount + plan.quote.fee_reserve +
                    plan.inputFee === review.maximum);
                plan.app = {owner:call.id, event:call.event, terms:{invoice:payment.request,
                    payment_hash:payment.paymentHash, amount:msat(payment.amount), type:"outgoing",
                    state:"pending", created_at:now(), fees_paid:0}};
                check(unexpired(payment.request),"PAYMENT_FAILED");
                budget(next,call,review.maximum);
                return session.commit(box,next,current => budget(current,call,review.maximum));
            }
            return session.commit(box,next);
        },
    };
}

// No automatic re-submission of a melt. Owner reconciliation uses this same path.
export const reconcile = (session,config) => recoverSpend(session,config,false);

function unexpired(request) {
    const {words} = bech32.decode(request,4096);
    const number = data => data.reduce((out,word) => out*32+word,0);
    const issued = number(words.slice(0,7));
    let seconds;
    for (let i=7;i<words.length-104;) {
        const size = words[i+1]*32+words[i+2];
        if (words[i] === 6) {
            // A minimal zero is encoded with no words. It is never payable.
            if (!size) return false;
            check(seconds === undefined && size <= 10);
            seconds = number(words.slice(i+3,i+3+size));
        }
        i += 3+size;
    }
    return now() < issued+(seconds ?? 3600);
}

function paid(state, owner, payment) {
    if (!state.paidInvoices?.includes(payment.paymentHash)) return;
    const previous = state.activity.find(entry => entry.app?.owner === owner &&
        entry.app.terms.payment_hash === payment.paymentHash && entry.app.terms.invoice === payment.request);
    check(previous,"RESTRICTED");
    return {preimage:previous.app.terms.preimage, fees_paid:previous.app.terms.fees_paid};
}

async function pay(session,config,call,state) {
    const params = call.params;
    fields(params,["invoice","amount"]);
    check(typeof params.invoice === "string" && params.invoice.length <= 4096);
    let payment;
    try { payment = parseInvoice(params.invoice); } catch { throw new Refusal("OTHER"); }
    check(params.amount === undefined || params.amount === msat(payment.amount));
    const known = paid(state,call.id,payment);
    if (known) return known;
    check(!state.bills?.some(row => row.terms?.payment_hash === payment.paymentHash),"RESTRICTED");
    if (state.pending) {
        check(state.pending.app?.owner === call.id && state.pending.paymentHash === payment.paymentHash &&
            state.pending.quote.request === payment.request, "RESTRICTED");
        await reconcile(session,config);
    } else {
        // Preserve reconciliation of an older authorized payment above.
        // A Direct-only wallet cannot start a fresh invoice payment.
        check(!config.internalOnly,"RESTRICTED");
        check(unexpired(payment.request),"PAYMENT_FAILED");
        check(msat(payment.amount) <= available(state),"INSUFFICIENT_BALANCE");
        let review;
        try {
            review = await reviewSpend(session,config,payment.request);
        } catch (error) {
            if (error instanceof SpendError && error.message.includes("cannot cover")) {
                throw new Refusal("INSUFFICIENT_BALANCE");
            }
            throw error;
        }
        budget(state,call,review.maximum);
        await confirmSpend(spendingSession(session,call,review),config,review);
    }
    const updated = (await session.read()).state;
    allowed(updated,call);
    const result = paid(updated,call.id,payment);
    check(result,"INTERNAL");
    return result;
}

export async function execute(session,config,call,rpc) {
    const {state} = await session.read();
    const g = allowed(state,call);
    const params = call.params;
    switch (call.method) {
    case "get_info":
        fields(params,[]);
        return {...await rpc({op:"test_node"}),alias:"Offline test",color:"#284660",
            network:"mainnet",methods:g.methods,
            extensions:g.methods.includes("list_transactions") ? ["05"] : []};
    case "get_balance":
        fields(params,[]);
        return {balance:available(state)};
    case "make_invoice": return make(session,call,rpc);
    case "list_transactions": return list(state,call.id,params);
    case "lookup_invoice": return lookup(state,call.id,params);
    case "pay_invoice": return pay(session,config,call,state);
    default: throw new Refusal("NOT_IMPLEMENTED");
    }
}
