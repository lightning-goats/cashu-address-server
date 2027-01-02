// Two independent NWC grants observe the same encrypted wallet through a
// second unlock. Nothing in this reference service may contact a provider.
import assert from "node:assert/strict";
import {unlockVault} from "../../../src/vault.js";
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

export async function openApps(guest) {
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
        assert.equal(state.agentAccess.grant.used,id);
        assert.equal(state.pending.internalOnly,true);
        assert.equal(state.pending.fees,0);
        assert.equal(state.pending.amount,1);
        assert.equal(state.pending.app,undefined);
        assert.equal(state.pending.inputs.reduce((sum,p)=>sum+p.amount,0),1);
        await both(async ({client,request})=>{
            const denied = await client.send(request);
            assert.equal(denied.result_type,"pay_invoice");
            assert.equal(denied.error.code,"RESTRICTED");
        });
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
            const request = client.request("pay_invoice",{invoice,amount:1000});
            grants.push({id:grant.id,request,client});
        }
        assert.notEqual(grants[0].id,grants[1].id);
        assert.notEqual(grants[0].request.pubkey,grants[1].request.pubkey);
        assert.notEqual(grants[0].request.id,grants[1].request.id);
        return {
            balance, reserved, close,
            async reopen(id) {
                assert.equal(checks,1);
                wallet.session=await unlock();
                // Repeat the same two signed requests after both vault
                // sessions and the original issuer have reopened.
                await reserved(id);
                console.log("PASS two NWC grants, 0/1000/0 msat, both payments refused during MCP reservation and after reopen");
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
