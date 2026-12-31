// Profile zap only. Both sides run disconnected, with a simulated external
// Lightning link and separate issuer databases. No internal invoice path.
import assert from "node:assert/strict";
import {hex} from "@scure/base";
import {finalizeEvent,generateSecretKey,getPublicKey,verifyEvent} from "nostr-tools/pure";
import {balance} from "../../../src/wallet.js";
import {parseInvoice} from "../../../src/spend.js";
import {lightningAddressQr} from "../../../src/payment-input.js";
import {failure} from "../fixture.mjs";
import {collect,execute,now,pair,sha} from "./account.mjs";
import {connect} from "./client.mjs";
import {action,lab} from "./lab.mjs";
import {Local,metrics,stored,uri} from "./relay.mjs";
import {listen,pairingUri} from "./service.mjs";

globalThis.WebSocket = Local;
const hash = text => sha(new TextEncoder().encode(text));
const address = "receiver@example.org";
const lnurl = lightningAddressQr(address);
const discovery = "https://example.org/.well-known/lnurlp/receiver";
const notify = "https://example.org/test-invoice";
const signer = generateSecretKey();
const info = {tag:"payRequest",allowsNostr:true,nostrPubkey:getPublicKey(signer),
    callback:notify,minSendable:1000,maxSendable:100000};
const payer = generateSecretKey();
let stage = "initialize";

function validate(text,receiver,amount) {
    const request = JSON.parse(text);
    assert(request.kind === 9734 && verifyEvent(request));
    // Small profile-only fixture. Never accept unrelated target tags.
    assert.deepEqual(request.tags,[["p",receiver],["P",info.nostrPubkey],["amount",String(amount)],
        ["relays",uri],["lnurl",lnurl]]);
    assert(amount >= info.minSendable && amount <= info.maxSendable);
    return request;
}

async function publish(wire,event) {
    await new Promise((resolve,reject) => {
        const timer = setTimeout(()=>reject(new Error("relay timeout")),3000);
        function onMessage(raw) {
            const [verb,id,ok] = JSON.parse(raw);
            if (verb !== "OK" || id !== event.id) return;
            clearTimeout(timer);
            wire.off("message",onMessage);
            if (ok) resolve();
            else reject(new Error("relay refusal"));
        }
        wire.on("message",onMessage);
        wire.send(JSON.stringify(["EVENT",event]));
    });
}

async function receipt(target,record,description) {
    if (!description) return;
    const request = validate(description,target.config.owner,record.amount);
    const invoice = parseInvoice(record.invoice);
    assert.equal(invoice.descriptionHash,await hash(description));
    assert.equal(invoice.paymentHash,record.payment_hash);
    assert.equal(invoice.amount*1000,record.amount);
    const authoritative = await target.rpc({op:"accepted",invoice:record.invoice});
    assert(authoritative && authoritative.payment_hash === invoice.paymentHash &&
        authoritative.amount === record.amount && authoritative.paid_at >= record.created_at);
    return finalizeEvent({kind:9735,content:"",created_at:authoritative.paid_at,
        tags:[["p",target.config.owner],["P",request.pubkey],["bolt11",record.invoice],
            ["description",description]]},signer);
}

async function round(zap,sender,target,client,merchant,wire) {
    const amount = 1000;
    const id = target.config.owner;
    const previous = await sender.snapshot(), received = await target.snapshot();
    const before = balance(await target.state());
    const publicationCount = metrics.deliveries;
    stage = "LNURL request";
    const discoveryResponse = await fetch(discovery);
    const server = await discoveryResponse.json();
    assert(server.allowsNostr && server.nostrPubkey === info.nostrPubkey);
    const url = new URL(server.callback);
    url.searchParams.set("amount",String(amount));
    let description;
    if (zap) {
        const tags = [["p",id],["P",info.nostrPubkey],["amount",String(amount)],["relays",uri],["lnurl",lnurl]];
        const signed = next => finalizeEvent({kind:9734,created_at:now(),tags:next,content:"test"},payer);
        const request = signed(tags);
        description = JSON.stringify(request);
        for (const altered of [tags.concat([tags[0]]),tags.slice(1),[tags[0],["P",id],...tags.slice(2)],
            [tags[0],tags[1],["amount","2000"],...tags.slice(3)],tags.concat([["e",id]])]) {
            assert.throws(()=>validate(JSON.stringify(signed(altered)),id,amount));
        }
        assert.throws(()=>validate(JSON.stringify({...request,content:"changed"}),id,amount));
        url.searchParams.set("nostr",description);
        url.searchParams.set("lnurl",lnurl);
    }
    const result = await fetch(url);
    const {pr} = await result.json();
    const invoice = parseInvoice(pr);
    const lookup = () => execute(target.session,target.config,
        action(merchant,"lookup_invoice",{invoice:pr}),target.rpc);
    const original = await lookup();
    if (zap) {
        await assert.rejects(receipt(target,original,description));
        assert.equal(invoice.descriptionHash,await hash(description));
    }
    assert(await sender.rpc({op:"link",invoice:pr}));
    stage = "held external payment";
    const event = client.request("pay_invoice",{invoice:pr,amount});
    assert.equal((await client.send(event)).error.code,"INTERNAL");
    assert(await sender.rpc({op:"awaiting",invoice:pr}));
    assert.equal((await lookup()).state,"pending");
    assert.equal(metrics.deliveries,publicationCount);
    // Simulate an external payment at the recipient, then lose the status
    // reply on each side. No app has a preimage while the payer is pending.
    stage = "external acceptance";
    const proof = await target.rpc({op:"accept",invoice:pr});
    assert.equal(await target.rpc({op:"accept",invoice:pr}),proof);
    await target.reopen();
    await sender.reopen();
    assert.equal((await client.send(event)).error.code,"INTERNAL");
    for (let i=0;i<2;i++) {
        assert.equal(await sender.rpc({op:"finish",invoice:pr,proof}),"settled");
    }
    stage = "original result";
    const paid = (await client.send(event)).result;
    assert.equal(paid.fees_paid,1000);
    assert.equal(await sha(hex.decode(paid.preimage)),invoice.paymentHash);
    assert.deepEqual((await client.call("pay_invoice",{invoice:pr})).result,paid);
    assert.equal(balance(await target.state()),before);
    const tx = await lookup();
    const message = await receipt(target,tx,description);
    if (zap) {
        stage = "receipt publication";
        await assert.rejects(receipt(target,tx,description+" "));
        assert.equal(message.created_at,(await target.rpc({op:"accepted",invoice:pr})).paid_at);
        assert.equal(balance(await target.state()),before);
        assert.equal((await target.snapshot()).calls.issued,received.calls.issued);
        const attribute = new Set();
        for (let i=0;i<2;i++) {
            await publish(wire,message);
            const entry = stored.get(message.id);
            assert(verifyEvent(entry) && entry.kind === 9735 && entry.pubkey === info.nostrPubkey);
            assert.equal(entry.created_at,message.created_at);
            assert.deepEqual(entry.tags,[["p",id],["P",getPublicKey(payer)],["bolt11",pr],["description",description]]);
            validate(entry.tags[3][1],id,amount);
            attribute.add(invoice.paymentHash);
        }
        await target.reopen();
        const retry = await receipt(target,await lookup(),description);
        assert.equal(retry.id,message.id);
        assert.equal(attribute.size,1);
        assert.equal([...stored.values()].filter(e=>e.kind===9735).length,1);
        assert.equal(metrics.deliveries-publicationCount,2);
    } else {
        assert.equal(message,undefined);
        assert.equal(metrics.deliveries,publicationCount);
    }
    stage = "recipient returns";
    const collectOnce = () => collect(target.session,target.config,target.rpc,invoice.paymentHash);
    assert.deepEqual(await collectOnce(),{kind:"credited",sats:1});
    await target.reopen();
    assert.deepEqual(await collectOnce(),{kind:"duplicate",sats:0});
    assert.equal(balance(await target.state()),before+1);
    stage = "two independent issuer ledgers";
    const debit = await sender.snapshot(), credit = await target.snapshot();
    assert.equal(debit.melts-previous.melts,1);
    assert.equal(debit.calls.dispatch-(previous.calls.dispatch ?? 0),1);
    assert.equal(credit.calls.inflow-(received.calls.inflow ?? 0),1);
    assert.equal(credit.calls.issued-(received.calls.issued ?? 0),1);
    assert.deepEqual([previous.backing-debit.backing,credit.backing-received.backing],[2,1]);
    assert.equal(debit.outstanding,debit.backing);
    assert.equal(credit.outstanding,credit.backing);
    console.log("PASS",zap ? "profile zap, one 9735 on retry" : "ordinary, no 9735",
        "one external test dispatch, 1 sat received, 1 sat routing fee");
}

async function run() {
    const sender = await lab(process.argv[2]);
    const target = await lab(process.argv[2],"invoice",true);
    let host,client;
    try {
        const merchant = await pair(target.session,{budget:0,expires:now()+500,
            permissions:["make_invoice","lookup_invoice"]});
        const app = await pair(sender.session,{budget:20000,expires:now()+500});
        host = await listen(sender,app.id);
        client = await connect(pairingUri(app));
        // The two test stores and the local LNURL fixture have no network fallback.
        globalThis.fetch = async (resource,init={}) => {
            const url = new URL(resource);
            if (url.origin === target.config.mint) return target.http(url,init);
            if (url.origin === sender.config.mint) return sender.http(url,init);
            assert.equal(init.method ?? "GET","GET");
            if (url.href === discovery) return Response.json(info);
            assert.equal(url.origin+url.pathname,notify);
            const params = url.searchParams;
            const amount = Number(params.get("amount"));
            const text = params.get("nostr");
            if (text !== null) {
                assert.equal(params.get("lnurl"),lnurl);
                validate(text,target.config.owner,amount);
            }
            const description_hash = await hash(text ?? "ordinary");
            const bill = await execute(target.session,target.config,
                action(merchant,"make_invoice",{amount,description_hash}),target.rpc);
            return Response.json({pr:bill.invoice});
        };
        await round(false,sender,target,client,merchant,host.wire);
        await round(true,sender,target,client,merchant,host.wire);
        assert.equal((await target.state()).activity.length,2);
        assert.equal((await sender.state()).activity.length,2);
        assert.equal(sender.errors,0);
    } finally {
        client?.wire.close();
        host?.wire.close();
        await target.close().catch(e=>failure("target close",e));
        await sender.close().catch(e=>failure("sender close",e));
    }
}
await run().catch(e=>failure(stage,e));
