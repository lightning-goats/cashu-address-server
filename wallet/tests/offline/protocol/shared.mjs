// Send, NWC and a scoped agent share two real wallet sessions. Only the
// isolated simulation can answer the invoice. No separate agent balance.
import assert from "node:assert/strict";
import {generateSecretKey} from "nostr-tools/pure";
import {hex} from "@scure/base";
import {startAutomaticClaims} from "../../../src/automatic-claims.js";
import {confirmCashuSend} from "../../../src/cashu-send.js";
import {deliverDirectCashu} from "../../../src/direct-delivery.js";
import {balance,receiveRequest} from "../../../src/wallet.js";
import {failure} from "../fixture.mjs";
import {choose,recheck} from "../route.mjs";
import {collect,now,pair,revoke,sha} from "./account.mjs";
import {connect} from "./client.mjs";
import {agentFixture,signedCommand} from "./agent.mjs";
import {lab,otherWallet} from "./lab.mjs";
import {faultNextGift,gifts,Local,stored,uri} from "./relay.mjs";
import {listen,pairingUri} from "./service.mjs";

globalThis.WebSocket = Local;
const address = "receiver@wallet.example.org";
const wires = [];
let stage = "wallet setup";

async function app(wallet,budget) {
    const grant = await pair(wallet.session,{budget,expires:now()+600});
    const host = await listen(wallet,grant.id);
    const client = await connect(pairingUri(grant));
    wires.push(host.wire,client.wire);
    return client;
}

async function replayGifts(wallet,count) {
    let close, timer;
    const results = [];
    try {
        return await new Promise((resolve,reject)=>{
            timer = setTimeout(()=>reject(new Error("missing delivery")),10000);
            close = startAutomaticClaims(wallet.session,wallet.config,{
                canClaim:()=>wallet.live,onStatus(){},
                onChange(result) {
                    results.push(result);
                    if (results.length === count) resolve(results);
                },
            });
        });
    } finally {
        clearTimeout(timer);
        close?.();
    }
}
async function checkBalance(wallet,sats) {
    assert.equal(balance(await wallet.state()),sats);
    assert.equal((await wallet.app.call("get_balance",{})).result.balance,sats*1000);
}

async function run() {
    const first = await lab(process.argv[2],"simulation");
    try {
        Object.assign(first.config,{cas:"https://wallet.example.org",relay:uri+"/",
            deliveryRelay:uri+"/",directCashu:true});
        const peer = await otherWallet(first);
        first.app = await app(first,0);
        peer.app = await app(peer,101000);
        const agent = await pair(peer.session,{budget:21000,expires:now()+600,channel:"agent",
            permissions:["get_balance","pay_invoice","lookup_invoice"]});
        const {prepare,submit} = agentFixture(peer,agent.id);
        const useAgent = async (method,params) => {
            const command = await prepare(method,params);
            return submit(command,await signedCommand(command,agent.secret));
        };
        const agentBalance = () => useAgent("get_balance");
        stage = "agent session and scope";
        await assert.rejects(useAgent("list_transactions",{}),{code:"RESTRICTED"});
        const stale = await prepare("get_balance");
        const signed = await signedCommand(stale,agent.secret);
        await peer.reopen();
        await assert.rejects(submit(stale,signed));
        const valid = await prepare("get_balance"), proof = await signedCommand(valid,agent.secret);
        assert.equal((await submit(valid,proof)).balance,0);
        await assert.rejects(submit(valid,proof));
        const directory = {address,direct_request:receiveRequest(await peer.state(),peer.config)};
        globalThis.fetch = async (url,options) => {
            if (url.origin === first.config.mint) return first.http(url,options);
            assert.equal(url.href,first.config.cas+"/api/v1/direct-cashu/receiver");
            assert.equal(options.method,"GET");
            return Response.json(directory);
        };

        let count = 0;
        for (const sats of [1,21,100]) {
            const amount = sats*1000;
            stage = "address-only consent";
            await checkBalance(first,122);
            await checkBalance(peer,0);
            peer.live = false;
            const intent = {method:"address",address,amount:sats};
            const route = await choose(first.session,first.config,intent);
            assert.equal(route.kind,"direct");
            const pending = await recheck(first.session,first.config,intent,route);
            const sent = await confirmCashuSend(first.session,first.config,pending);
            assert.equal(sent.kind,"ready");
            await checkBalance(first,122-sats);
            assert.equal((await first.snapshot()).invoices,count);
            stage = "saved gift over the relay";
            const deliver = () => deliverDirectCashu(first.session,first.config,sent.id);
            faultNextGift("refuse");
            await assert.rejects(deliver(),/not confirmed/);
            const saved = (await first.state()).outbox.at(-1).gift;
            assert(!stored.has(saved.id));
            await first.reopen();
            faultNextGift("lost");
            await assert.rejects(deliver(),/not confirmed/);
            assert.equal(stored.get(saved.id).id,saved.id);
            assert.equal(balance(await peer.state()),0);
            await first.reopen();
            await deliver();
            assert.equal(gifts.get(saved.id).attempts,3);
            assert.equal(gifts.size,++count);
            assert.equal((await first.state()).outbox.at(-1).delivered,true);
            stage = "offline recipient reconnect and replay";
            await peer.reopen();
            peer.live = true;
            const delivered = await replayGifts(peer,count);
            assert.deepEqual(delivered.filter(e=>e.kind !== "duplicate"),[{kind:"credited",sats}]);
            await peer.reopen();
            const again = await replayGifts(peer,count);
            assert(again.every(e=>e.kind==="duplicate" && e.sats===0));
            await checkBalance(peer,sats);
            assert.equal((await agentBalance()).balance,amount);
            assert.equal((await peer.state()).pending,null);

            stage = "same balance via explicit invoice";
            const bill = (await first.app.call("make_invoice",{amount,description:"return"})).result;
            const terms = {invoice:bill.invoice};
            const plan = await choose(peer.session,peer.config,{method:"pay_invoice",amount:sats,...terms});
            assert.equal(plan.kind,"invoice-review");
            assert.equal(plan.payment.paymentHash,bill.payment_hash);
            const machine = sats===21;
            const fromAgent = () => useAgent("pay_invoice",terms);
            const checkpoint = await peer.snapshot();
            const revision = (await peer.session.read()).box.revision;
            const preparePay = () => prepare("pay_invoice",terms);
            const spoof = await preparePay();
            await assert.rejects(submit(spoof,await signedCommand(spoof,generateSecretKey())));
            const aged = await preparePay();
            await assert.rejects(submit(aged,await signedCommand(aged,agent.secret,now()-120)));
            const altered = await preparePay();
            const approved = await signedCommand(altered,agent.secret);
            altered.body.maximum++;
            await assert.rejects(submit(altered,approved));
            const expiredSession = await preparePay();
            const consent = await signedCommand(expiredSession,agent.secret);
            peer.live = false;
            await assert.rejects(submit(expiredSession,consent));
            peer.live = true;
            assert.deepEqual(await peer.snapshot(),checkpoint);
            assert.equal((await peer.session.read()).box.revision,revision);
            const pay = async () => machine ? fromAgent() :
                (await peer.app.call("pay_invoice",terms)).result;
            const paid = await pay();
            assert.equal(paid.fees_paid,0);
            assert.equal(await sha(hex.decode(paid.preimage)),bill.payment_hash);
            await peer.reopen();
            assert.deepEqual(await pay(),paid);
            if (machine) {
                assert.equal((await peer.app.call("pay_invoice",terms)).error.code,"RESTRICTED");
            } else {
                await assert.rejects(fromAgent(),{code:"RESTRICTED"});
            }
            await checkBalance(peer,0);
            assert.equal((await agentBalance()).balance,0);
            assert.deepEqual(await collect(first.session,first.config,first.rpc,bill.payment_hash),
                {kind:"credited",sats});
            await first.reopen();
            await checkBalance(first,122);
            stage = "one history and conserved liability";
            for (const [wallet,out] of [[first,"sent"],[peer,"received"]]) {
                const state = await wallet.state();
                assert.equal(state.pending,null);
                assert.equal(state.activity.length,2*count);
                assert.deepEqual(state.activity.slice(-2).map(e=>[e.direction,e.amount,e.fee]),
                    [[out,sats,0],[out==="sent"?"received":"sent",sats,0]]);
            }
            const end = await first.snapshot();
            assert.deepEqual([end.transitions,end.invoices,end.claims,end.dispatch,end.fees,end.backing],
                [count,count,3*count,0,0,122]);
            console.log("PASS shared",sats,"sat Direct delivery and simulated invoice via",machine?"agent":"NWC");
        }
        const beforeRevoke = await prepare("get_balance");
        const approval = await signedCommand(beforeRevoke,agent.secret);
        await revoke(peer.session,agent.id);
        await assert.rejects(submit(beforeRevoke,approval),{code:"UNAUTHORIZED"});
        await peer.reopen();
        await assert.rejects(agentBalance(),{code:"UNAUTHORIZED"});
        assert.equal(first.errors+peer.errors,0);
        console.log("PASS fresh scoped agent, wrong signer, changed maximum, lost session and revocation");
        console.log("PASS 3 identical gift submissions per handoff, 6 entries per wallet, zero extra claims");
    } finally {
        for (const wire of wires) if (wire.readyState === 1) wire.close();
        await first.close();
    }
}
await run().catch(e=>failure(stage,e));
