// Disposable restore, availability and revocation checks. No browser or external socket.
import assert from "node:assert/strict";
import {once} from "node:events";
import {IDBFactory} from "fake-indexeddb";
import {balance, reconcileRestored} from "../../../src/wallet.js";
import {failure} from "../fixture.mjs";
import {available, now, pair, reconcile, revoke} from "./account.mjs";
import {connect} from "./client.mjs";
import {lab} from "./lab.mjs";
import {Local} from "./relay.mjs";
import {info, listen, pairingUri, response} from "./service.mjs";

globalThis.WebSocket = Local;
let stage = "start";
async function run() {
    const wallet = await lab(process.argv[2]);
    const wires = [];
    const {config,rpc,snapshot} = wallet;
    async function start(grant) {
        const service = await listen(wallet,grant.id);
        wires.push(service.wire);
        return service;
    }
    async function connectClient(grant) {
        const client = await connect(pairingUri(grant));
        wires.push(client.wire);
        return client;
    }
    const create = () => pair(wallet.session,{budget:50000,expires:now()+300});
    const resetStorage = () => { globalThis.indexedDB = new IDBFactory(); };
    try {
        stage = "stale backup before revocation";
        const a = await create();
        await start(a);
        const client = await connectClient(a);
        const original = (await wallet.session.read()).box;
        assert.equal((await client.call("get_balance")).result.balance,256000);
        await revoke(wallet.session,a.id);
        assert.equal(await info(wallet,a.id),undefined);
        await wallet.reopen();
        resetStorage();
        await wallet.restore(original);
        assert.equal(available(await wallet.state()),0);
        assert.equal(await client.send(client.request("get_balance"),true),null);
        await assert.rejects(create());
        assert.deepEqual(await reconcileRestored(wallet.session,config),{kind:"checked",spent:0});
        await wallet.reopen();
        assert.equal(await info(wallet,a.id),undefined);
        assert.equal(await client.send(client.request("get_balance"),true),null);
        assert((await wallet.state()).connections.every(item => item.revoked && !item.server));
        console.log("PASS restoring a pre-revocation backup retires the old grant before service resumes");

        stage = "availability";
        const next = await create();
        assert.notEqual(a.id,next.id);
        const service = await start(next);
        const app = await connectClient(next);
        const order = await rpc({op:"order",msat:1000});
        const pay = app.request("pay_invoice",{invoice:order.invoice});
        const initial = (await wallet.session.read()).box.revision;
        wallet.live = false;
        assert.equal(await app.send(pay,true),null); // background
        wallet.session = undefined; // locked
        assert.equal(await app.send(pay,true),null);
        const closed = once(service.wire,"close");
        service.wire.close();
        await closed;
        assert.equal(await app.send(pay,true),null); // app open, wallet closed
        await wallet.reopen();
        wallet.live = true;
        assert.equal(await app.send(pay,true),null); // wallet unlocked, relay disconnected
        assert.equal((await wallet.session.read()).box.revision,initial);
        assert.equal((await snapshot()).melts,0);
        await start(next);
        assert.equal((await app.call("get_balance")).result.balance,256000);
        console.log("PASS no debit in background, locked, closed or disconnected states");

        stage = "lock at final input check";
        const originalFetch = globalThis.fetch;
        let locked = false;
        globalThis.fetch = async (url,options) => {
            const result = await originalFetch(url,options);
            if (url.pathname === "/v1/checkstate") {
                locked = true;
                wallet.live = false;
            }
            return result;
        };
        try { assert.equal(await response(wallet,next.id,pay),undefined); }
        finally { globalThis.fetch = originalFetch; }
        assert(locked);
        assert.equal((await wallet.session.read()).box.revision,initial);
        assert.equal((await snapshot()).melts,0);
        wallet.live = true;
        console.log("PASS loss of foreground before commitment prevents reservation and dispatch");

        stage = "pending backup after one dispatch";
        await rpc({op:"hold",enabled:true});
        assert.equal((await app.send(pay)).error.code,"INTERNAL");
        const checkpoint = await wallet.session.read();
        assert.equal(checkpoint.state.pending.app.owner,next.id);
        assert.equal((await snapshot()).melts,1);
        await revoke(wallet.session,next.id);
        resetStorage();
        await wallet.restore(checkpoint.box);
        assert.equal(await info(wallet,next.id),undefined);
        assert.deepEqual(await reconcileRestored(wallet.session,config),{kind:"pending-operation"});
        await rpc({op:"hold",enabled:false});
        assert.equal((await reconcile(wallet.session,config)).kind,"paid");
        assert.deepEqual(await reconcileRestored(wallet.session,config),{kind:"checked",spent:0});
        await wallet.reopen();
        const state = await wallet.state();
        assert.equal(state.activity.length,1);
        assert.equal(state.activity[0].fee,1);
        assert.equal(balance(state),254);
        assert.equal(state.pending,null);
        assert.equal(await app.send(pay,true),null);
        assert.equal(await info(wallet,next.id),undefined);
        const replacement = await create();
        await start(replacement);
        const resumed = await connectClient(replacement);
        assert.equal((await resumed.call("get_balance")).result.balance,254000);
        assert.equal((await resumed.call("lookup_invoice",{invoice:order.invoice})).error.code,"NOT_FOUND");
        assert.equal((await resumed.call("pay_invoice",{invoice:order.invoice})).error.code,"RESTRICTED");
        stage = "expiration across reconnect";
        const expires = now()+2;
        const short = await pair(wallet.session,{budget:50000,expires});
        await start(short);
        const temporary = await connectClient(short);
        const late = temporary.request("pay_invoice",{invoice:order.invoice});
        assert.equal((await temporary.call("get_balance")).result.balance,254000);
        await new Promise(resolve => setTimeout(resolve, Math.max(0,expires*1000-Date.now()+30)));
        await wallet.reopen();
        assert.equal(await info(wallet,short.id),undefined);
        assert.equal(await temporary.send(late,true),null);
        console.log("PASS expired grant silent across reopen even for a previously signed request");
        const final = await snapshot();
        assert.deepEqual([final.melts,final.calls.dispatch,final.calls.settled,wallet.errors],[1,1,1,0]);
        console.log("PASS pending owner reconciliation after restore, 1 debit, old grant silent, new grant isolated");
    } finally {
        for (const wire of wires) if (wire.readyState === 1) wire.close();
        await wallet.close();
    }
}
await run().catch(e => failure(stage,e));
