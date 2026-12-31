// Synthetic inbound exclusion only. The public issuer guard must still refuse.
import assert from "node:assert/strict";
import {createRequire} from "node:module";
import {hex} from "@scure/base";
import {generateSecretKey,getPublicKey} from "nostr-tools/pure";
import {createVault,unlockVault} from "../../../src/vault.js";
import {newWallet,balance} from "../../../src/wallet.js";
import {failure} from "../fixture.mjs";
import {available,collect,methods,now,pair,sha,sharedSession} from "./account.mjs";
import {connect} from "./client.mjs";
import {lab} from "./lab.mjs";
import {Local} from "./relay.mjs";
import {listen,pairingUri} from "./service.mjs";

globalThis.WebSocket = Local;
const {NWCClient} = createRequire(import.meta.url)("@getalby/sdk");
let stage = "setup";
const wires = [];
async function otherWallet(first) {
    const config = {...first.config,owner:getPublicKey(generateSecretKey())};
    const passphrase = crypto.randomUUID();
    return {
        config, live:true, errors:0, rpc:first.rpc, snapshot:first.snapshot,
        session:sharedSession(await createVault(config,passphrase,newWallet()),config),
        async reopen() {
            await first.rpc({op:"reopen"});
            this.session = sharedSession(await unlockVault(config,passphrase),config);
        },
        async state() { return (await this.session.read()).state; },
    };
}

async function pairClient(wallet,budget) {
    const grant = await pair(wallet.session,{budget,expires:now()+600});
    const service = await listen(wallet,grant.id);
    const client = await connect(pairingUri(grant));
    wires.push(service.wire,client.wire);
    return {grant,client};
}

async function round(payer,recipient,sats,loseReply) {
    stage = "original signed project invoice";
    const first = await payer.snapshot();
    const from = balance(await payer.state()), to = balance(await recipient.state());
    const amount = sats*1000;
    const invoice = (await recipient.app.client.call("make_invoice",{amount,description:"disposable"})).result;
    assert.equal(invoice.amount,amount);
    assert.equal(invoice.state,"pending");
    const check = {payment_hash:invoice.payment_hash};
    assert.equal((await recipient.app.client.call("lookup_invoice",check)).result.preimage,undefined);
    recipient.live = false;
    const terms = {invoice:invoice.invoice};
    const event = payer.app.client.request("pay_invoice",terms);
    stage = "mock exclusive decision";
    let result;
    if (loseReply) {
        // The mint has committed but the wallet has received no settlement proof.
        payer.discard = "/v1/melt/bolt11";
        const interrupted = await payer.app.client.send(event);
        assert.equal(interrupted.error.code,"INTERNAL");
        assert.equal(payer.discard,null);
        const pending = await payer.state();
        assert.equal(pending.pending.paymentHash,invoice.payment_hash);
        assert.equal(available(pending),(from-sats)*1000);
        assert.equal((await payer.snapshot()).transitions,first.transitions+1);
        await payer.reopen();
        assert.equal((await payer.other.client.call("pay_invoice",terms)).error.code,"RESTRICTED");
        result = (await payer.app.client.send(event)).result;
    } else if (payer.sdk) {
        result = await payer.sdk.payInvoice(terms);
    } else {
        result = (await payer.app.client.send(event)).result;
    }
    assert.equal(result.fees_paid,0);
    assert.equal(await sha(hex.decode(result.preimage)),invoice.payment_hash);
    stage = "sender lookup and replay";
    await payer.reopen();
    const lookup = (await payer.app.client.call("lookup_invoice",check)).result;
    assert.equal(lookup.state,"settled");
    assert.deepEqual([lookup.amount,lookup.fees_paid,lookup.preimage],[amount,0,result.preimage]);
    assert.deepEqual((await payer.app.client.send(event)).result,result);
    assert.deepEqual((await payer.app.client.call("pay_invoice",terms)).result,result);
    assert.equal((await payer.other.client.call("lookup_invoice",check)).error.code,"NOT_FOUND");
    assert.equal((await payer.other.client.call("pay_invoice",terms)).error.code,"RESTRICTED");
    const settled = await payer.state();
    assert.equal(settled.pending,null);
    assert.equal(balance(settled),from-sats);
    assert.equal(settled.activity.at(-1).fee,0);
    assert.equal((await payer.app.client.call("get_balance",{})).result.balance,(from-sats)*1000);
    assert.equal(balance(await recipient.state()),to);
    stage = "offline receipt";
    await recipient.reopen();
    recipient.live = true;
    const receive = () => collect(recipient.session,recipient.config,recipient.rpc,invoice.payment_hash);
    assert.deepEqual(await receive(),{kind:"credited",sats});
    await recipient.reopen();
    assert.deepEqual(await receive(),{kind:"duplicate",sats:0});
    const bill = (await recipient.app.client.call("lookup_invoice",check)).result;
    assert.deepEqual([bill.state,bill.amount,bill.preimage,bill.fees_paid],["settled",amount,result.preimage,0]);
    assert.equal(balance(await recipient.state()),to+sats);
    assert.equal((await recipient.state()).activity.at(-1).fee,0);
    for (const [wallet,direction] of [[payer,"outgoing"],[recipient,"incoming"]]) {
        const {transactions,total_count} = (await wallet.app.client.call("list_transactions",{})).result;
        assert.equal(total_count,first.transitions+1);
        const matches = transactions.filter(t => t.payment_hash === invoice.payment_hash);
        assert.equal(matches.length,1);
        assert.deepEqual([matches[0].type,matches[0].amount,matches[0].fees_paid],[direction,amount,0]);
        assert.equal((await wallet.other.client.call("list_transactions",{})).result.total_count,0);
        assert.equal((await wallet.state()).activity.length,first.transitions+1);
    }
    const end = await payer.snapshot();
    assert.equal(end.invoices,first.invoices+1);
    assert.equal(end.transitions,first.transitions+1);
    assert.equal(end.claims,first.claims+1);
    assert.equal(end.requests.exclude,(first.requests.exclude ?? 0)+1);
    assert.deepEqual([end.backing,first.backing,end.dispatch,end.fees],[122,122,0,0]);
}

async function run() {
    const first = await lab(process.argv[2],"simulation");
    try {
        const peer = await otherWallet(first);
        for (const wallet of [first,peer]) {
            wallet.app = await pairClient(wallet,122000);
            wallet.other = await pairClient(wallet,122000);
            assert.deepEqual((await wallet.app.client.call("get_info",{})).result.methods,methods);
        }
        peer.sdk = new NWCClient({nostrWalletConnectUrl:pairingUri(peer.app.grant),
            logger:{info(){},error(){},debug(){},warn(){}}});
        try {
            for (const sats of [1,21,100]) {
                await round(first,peer,sats,true);
                await round(peer,first,sats,false);
                assert.equal(balance(await first.state()),122);
                assert.equal(balance(await peer.state()),0);
                console.log("PASS simulated inbound fence,",sats,"sat NWC both ways, exact proof, fee 0, offline and replay");
            }
            const end = await first.snapshot();
            assert.equal((await first.state()).activity.length,6);
            assert.equal((await peer.state()).activity.length,6);
            assert.equal(first.errors+peer.errors,0);
            assert.deepEqual([end.transitions,end.claims,end.restores],[6,6,12]);
            console.log("PASS 6 mock decisions, 6 original locked entitlements and 6 redemptions, no external dispatch");
            console.log("PASS mock provider exclusion, query and proof calls",end.requests.exclude,end.requests.query,end.requests.proof);
        } finally { peer.sdk.close(); }
    } finally {
        for (const wire of wires) if (wire.readyState === 1) wire.close();
        await first.close();
    }
}
await run().catch(e=>failure(stage,e));
