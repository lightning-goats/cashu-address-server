import assert from "node:assert/strict";
import {hex} from "@scure/base";
import {balance,recoverPending} from "../../../src/wallet.js";
import {confirmSpend, reviewSpend} from "../../../src/spend.js";
import {failure} from "../fixture.mjs";
import {action,lab} from "./lab.mjs";
import {available,collect,execute,now,pair,reconcile,revoke,sha} from "./account.mjs";

let stage = "start";
async function check() {
    const wallet = await lab(process.argv[2],"old");
    const {config,rpc,snapshot} = wallet;
    const use = call => execute(wallet.session,config,call,rpc);
    try {
        const a = await pair(wallet.session,{budget:5000,expires:now()+300});
        const b = await pair(wallet.session,{budget:100000,expires:now()+300});
        const agent = await pair(wallet.session,{budget:100000,expires:now()+300,channel:"agent"});
        const ask = (client,invoice) => action(client,"pay_invoice",{invoice},client===agent ? "agent" : "app");
        stage = "lost external result";
        const order = await rpc({op:"order",msat:1000});
        const call = ask(a,order.invoice);
        wallet.discard = "/v1/melt/bolt11";
        // Lose the reply, then stop the issuer status read from masking the interruption.
        const http = globalThis.fetch;
        let dropped = false;
        globalThis.fetch = async (url,options) => {
            if (dropped) throw new Error("fixture disconnected");
            try { return await http(url,options); }
            catch (error) { dropped = true; throw error; }
        };
        await assert.rejects(use(call), {code:"INTERNAL"});
        assert(dropped && wallet.discard === null);
        globalThis.fetch = http;
        assert.equal(available(await wallet.state()),0);
        assert.equal((await use(action(a,"get_balance",{}))).balance,0);
        await wallet.reopen();
        stage = "same grant result recovery";
        await assert.rejects(use(ask(b,order.invoice)),{code:"RESTRICTED"});
        const result = await use(call);
        assert.equal(result.fees_paid,2000);
        assert.equal(await sha(hex.decode(result.preimage)),order.payment_hash);
        assert.deepEqual(await use(ask(a,order.invoice)),result);
        await assert.rejects(use(ask(b,order.invoice)),{code:"RESTRICTED"});
        await assert.rejects(use(action(b,"lookup_invoice",{payment_hash:order.payment_hash})),{code:"NOT_FOUND"});
        await wallet.reopen();
        let snap = await snapshot();
        assert.deepEqual([snap.outstanding,snap.fees,snap.backing,snap.melts,snap.calls.dispatch],[253,1,254,1,1]);
        assert.equal(balance(await wallet.state()),253);
        assert.equal((await wallet.state()).activity.length,1);
        stage = "maximum debit";
        const second = await rpc({op:"order",msat:1000});
        await assert.rejects(use(ask(a,second.invoice)),{code:"QUOTA_EXCEEDED"});
        assert.equal((await snapshot()).melts,1);
        console.log("PASS one spend after response loss, 1 sat amount, 1 input fee, 1 routing fee, 253 change");
        stage = "concurrent authorization";
        const commands = await Promise.all([1,2,3,4].map(n=>rpc({op:"order",msat:n*1000})));
        const c = await pair(wallet.session,{budget:90000,expires:now()+300});
        const review = await reviewSpend(wallet.session,config,commands[0].invoice);
        const tab = wallet.session;
        await wallet.reopen();
        await rpc({op:"hold",enabled:true});
        const contenders = await Promise.allSettled([
            use(ask(b,commands[1].invoice)),use(ask(agent,commands[2].invoice)),
            use(ask(c,commands[3].invoice)),confirmSpend(tab,config,review),
        ]);
        assert(contenders.every(r=>r.status==="rejected" || r.value.kind==="pending"));
        const pending = (await wallet.state()).pending;
        assert.equal(pending.kind,"melt");
        const reserved = pending.payload.inputs.reduce((n,p)=>n+p.amount,0);
        assert.equal(available(await wallet.state()),(253-reserved)*1000);
        assert.equal((await snapshot()).melts,2);
        assert.equal((await snapshot()).calls.dispatch,2);
        await wallet.reopen();
        await rpc({op:"hold",enabled:false});
        const {recoverSpend} = await import("../../../src/spend.js");
        const recovered = pending.app ? await reconcile(wallet.session,config) : await recoverSpend(wallet.session,config);
        assert.equal(recovered.kind,"paid");
        const state = await wallet.state();
        assert.equal(state.activity.length,2);
        assert.equal(state.pending,null);
        assert.equal(balance(state),253-pending.quote.amount-2);
        assert.equal((await snapshot()).calls.dispatch,2);
        console.log("PASS one winner among Send, two grants and one scoped agent, held across reopen");
        stage = "revocation while a committed quote is pending";
        const third = await rpc({op:"order",msat:1000});
        await rpc({op:"hold",enabled:true});
        const last = ask(b,third.invoice);
        await assert.rejects(use(last),{code:"INTERNAL"});
        assert.equal((await wallet.state()).pending.app.owner,b.id);
        await revoke(wallet.session,b.id);
        await wallet.reopen();
        await assert.rejects(use(last),{code:"UNAUTHORIZED"});
        await rpc({op:"hold",enabled:false});
        assert.equal((await recoverSpend(wallet.session,config)).kind,"paid");
        await assert.rejects(use(last),{code:"UNAUTHORIZED"});
        assert.equal((await snapshot()).calls.dispatch,3);
        console.log("PASS revoked grant denied before and after owner reconciliation");
        stage = "incoming app invoice";
        const incoming = action(c,"make_invoice",{amount:21000,description:"disposable"});
        const once = await use(incoming);
        assert.deepEqual(await use(incoming),once);
        assert.equal((await snapshot()).calls.created,2);
        const old = balance(await wallet.state());
        await wallet.reopen();
        const prior = (await wallet.session.read()).box.revision;
        const wrongProof = async request => {
            const result = await rpc(request);
            if (request.op === "test_evidence") result.preimage = "0".repeat(64);
            return result;
        };
        await assert.rejects(collect(wallet.session,config,wrongProof,once.payment_hash),{code:"INTERNAL"});
        assert.equal((await wallet.session.read()).box.revision,prior);
        assert.equal(balance(await wallet.state()),old);
        assert.equal((await snapshot()).calls.issued,1);
        console.log("PASS wrong incoming proof refused after issue, wallet unchanged");
        wallet.discard = "/v1/swap";
        assert.deepEqual(await collect(wallet.session,config,rpc,once.payment_hash), {kind:"pending"});
        await wallet.reopen();
        assert.deepEqual(await recoverPending(wallet.session,config), {kind:"credited",sats:20});
        assert.deepEqual(await collect(wallet.session,config,rpc,once.payment_hash), {kind:"duplicate",sats:0});
        const paid = await use(action(c,"lookup_invoice",{invoice:once.invoice}));
        assert.deepEqual([paid.state,paid.amount,paid.fees_paid],["settled",21000,1000]);
        assert.equal(await sha(hex.decode(paid.preimage)),once.payment_hash);
        snap = await snapshot();
        assert.equal(snap.calls.issued,1);
        assert.equal(balance(await wallet.state()),old+20);
        assert.equal(snap.outstanding,balance(await wallet.state()));
        assert.equal(snap.fees+snap.outstanding,snap.backing);
        console.log("PASS external control 21 sats gross, 1 claim fee, 20 available, 1 issued, replay 0");
    } finally {
        await wallet.close().catch(e=>failure("close",e));
    }
}

await check().catch(e=>failure(stage,e));
