// Two independent NWC grants observe the same encrypted wallet through a
// second unlock. Nothing in this reference service may contact a provider.
import assert from "node:assert/strict";
import {unlockVault,withWalletWriter} from "../../../src/vault.js";
import {setTimeout as pause} from "node:timers/promises";
import {parseInvoice} from "../../../src/spend.js";
import {fixture} from "../fixture.mjs";
import {now,pair,revoke,sharedSession} from "./account.mjs";
import {connect} from "./client.mjs";
import {Local} from "./relay.mjs";
import {info,listen,pairingUri} from "./service.mjs";

async function unpaidOrders() {
    // Construct two distinct signed, never-routable orders. Close the
    // generator before opening the clients. It cannot settle either one.
    const source = fixture(process.argv[2],"invoice");
    try {
        const before = await source.rpc({op:"snapshot"});
        const bills = await Promise.all([1,2].map(()=>source.rpc({op:"order",msat:1000})));
        assert.equal(new Set(bills.map(b=>b.payment_hash)).size,2);
        for (const bill of bills) {
            const parsed = parseInvoice(bill.invoice);
            assert.equal(parsed.amount,1);
            assert.equal(parsed.paymentHash,bill.payment_hash);
        }
        assert.deepEqual(await source.rpc({op:"snapshot"}),before);
        return bills.map(b=>b.invoice);
    } finally {
        await source.close();
    }
}

// Observe the real exclusive Web Lock queue. Do not replace the lock
// implementation, inject results or guess the winner from task timing.
async function writers(count) {
    const limit = Date.now()+4000;
    const selected = lock=>lock.name==="cas-manual-wallet-writer" && lock.mode==="exclusive";
    while (Date.now()<limit) {
        const {held,pending} = await navigator.locks.query();
        assert.equal(held.filter(selected).length,1);
        const n = pending.filter(selected).length;
        assert(n<=count);
        if (n===count) return;
        await pause(5);
    }
    assert.fail("writer queue timeout");
}

export async function openApps(guest,sendFirst) {
    const {config,password} = guest;
    assert.equal(config.internalOnly,true);
    const invoices = await unpaidOrders();
    const unlock = async () => sharedSession(await unlockVault(config,password),config);
    const wallet = {config,live:true,session:await unlock(),errors:0};
    const grants=[], wires=[];
    const close = () => {
        wallet.live=false;
        for (const socket of wires) socket.close();
    };
    let checks=0;
    const both = fn => Promise.all(grants.map(fn));
    async function refused(fresh=false) {
        await both(async ({client,request,terms})=>{
            const event = fresh ? client.request("pay_invoice",terms) : request;
            if (fresh) assert.notEqual(event.id,request.id);
            const denied = await client.send(event);
            assert.equal(denied.result_type,"pay_invoice");
            assert.equal(denied.error.code,"RESTRICTED");
        });
    }
    async function contend(send,execute,funds) {
        // Both previews refer to the same revision. Queue the real callers
        // in the specified order, then issue both signed NWC requests while
        // the full sat is still available and neither Direct plan is saved.
        let first,second;
        const submit = fn=>Promise.allSettled([fn()]).then(([result])=>result);
        await withWalletWriter(async()=>{
            await writers(0);
            const {box,state} = await wallet.session.read();
            assert.equal(state.pending,null);
            assert(!state.agentAccess.grant.used);
            first=submit(sendFirst ? send : execute);
            await writers(1);
            second=submit(sendFirst ? execute : send);
            await writers(2);
            await funds(1,0);
            await balance(1000);
            await refused();
            await writers(2);
            assert.equal((await guest.session.read()).box.revision,box.revision);
        });
        const [winner,loser] = await Promise.all([first,second]);
        assert.equal(winner.status,"fulfilled");
        if (sendFirst) {
            assert.equal(winner.value.kind,"pending");
            assert.equal(loser.status,"fulfilled");
            assert.equal(loser.value,"reconcile");
        } else {
            assert.equal(winner.value.status,"reserved");
            assert.equal(loser.status,"rejected");
            assert.match(loser.reason.message,/wallet changed/);
        }
        console.log("PASS MCP and Send queued on the same revision,",sendFirst?"Send":"MCP",
            "first, both NWC payments restricted before reservation");
    }
    async function balance(msat) {
        const a=await wallet.session.read(), b=await guest.session.read();
        assert.notEqual(wallet.session,guest.session);
        assert.equal(a.box.id,b.box.id);
        assert.equal(a.box.revision,b.box.revision);
        await both(async ({client})=>{
            const observed = await client.call("get_balance");
            assert.deepEqual(observed.result,{balance:msat});
            const list = await client.call("list_transactions",{unpaid:true});
            assert.deepEqual(list.result,{transactions:[],total_count:0});
        });
        assert.equal((await guest.session.read()).box.revision,b.box.revision);
        assert.equal(wallet.errors,0);
    }
    async function reserved(id) {
        await balance(0);
        const {box,state} = await wallet.session.read();
        assert.equal(state.pending.kind,"send");
        assert.equal(state.pending.id,id);
        assert.equal(state.agentAccess.grant.used,sendFirst ? undefined : id);
        if (sendFirst) assert.notEqual(state.agentAccess.grant.quote.operation,id);
        assert.equal(state.pending.internalOnly,true);
        assert.equal(state.pending.fees,0);
        assert.equal(state.pending.amount,1);
        assert.equal(state.pending.app,undefined);
        assert.equal(state.pending.inputs.reduce((sum,p)=>sum+p.amount,0),1);
        await refused();
        await refused(true);
        const current = await guest.session.read();
        assert.equal(current.box.revision,box.revision);
        assert.equal(current.state.pending.id,id);
        assert.equal(wallet.errors,0);
        checks++;
        return true;
    }
    try {
        for (const invoice of invoices) {
            const grant = await pair(wallet.session,{budget:1000,expires:now()+300,
                permissions:["get_balance","list_transactions","pay_invoice"]});
            const listener = await listen(wallet,grant.id);
            wires.push(listener.wire);
            // Keep Direct's separate loss and duplicate delivery fixture.
            const client = await connect(pairingUri(grant),Local);
            wires.push(client.wire);
            assert.equal(client.advertised.content,"get_balance list_transactions pay_invoice");
            const {state} = await wallet.session.read();
            const app = state.connections.find(c=>c.id===grant.id);
            assert.equal(app.budget,1000);
            assert(!app.revoked && app.expires>now());
            const terms = {invoice,amount:1000};
            const request = client.request("pay_invoice",terms);
            grants.push({id:grant.id,request,client,terms});
        }
        assert.notEqual(grants[0].id,grants[1].id);
        assert.notEqual(grants[0].request.pubkey,grants[1].request.pubkey);
        assert.notEqual(grants[0].request.id,grants[1].request.id);
        return {
            balance, contend, reserved, close,
            async reopen(id) {
                assert.equal(checks,1);
                wallet.session=await unlock();
                // Repeat the same two signed requests after both vault
                // sessions and the original issuer have reopened.
                await reserved(id);
                console.log("PASS two NWC grants, 0/1000/0 msat, both payments refused during the reservation and after reopen");
            },
            async restoring(vault) {
                const session=sharedSession(vault,config);
                const {state}=await session.read();
                assert.equal(state.restoreCheck,true);
                assert.equal(state.connections.length,2);
                assert(state.connections.every(c=>!c.revoked));
                await both(async ({id})=>assert.equal(await info({...wallet,session},id),undefined));
                return session;
            },
            async checkRestored(session) {
                const {state} = await session.read();
                assert.equal(state.agentAccess,undefined);
                assert.equal(state.connections.length,2);
                assert(state.connections.every(c=>c.revoked && !Object.hasOwn(c,"server")));
                await both(async ({id})=>assert.equal(await info({...wallet,session},id),undefined));
            },
            async revoke() {
                assert.equal(checks,2);
                // Restoring an independent stale backup did not change
                // the active wallet. Revoke the original grants locally.
                await balance(0);
                for (const {id,client} of grants) {
                    await revoke(wallet.session,id);
                    assert.equal(await info(wallet,id),undefined);
                    assert.equal(await client.send(client.request("get_balance"),true),null);
                    if (id===grants[0].id) {
                        assert.equal((await grants[1].client.call("get_balance")).result.balance,0);
                    }
                }
                wallet.session=await unlock();
                await both(async ({id})=>assert.equal(await info(wallet,id),undefined));
                assert.equal(wallet.errors,0);
                console.log("PASS separate revocation, stale restore retained no MCP or NWC authority, no NWC invoice entries");
            },
        };
    } catch (error) {
        close();
        throw error;
    }
}
