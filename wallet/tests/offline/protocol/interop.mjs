import assert from "node:assert/strict";
import {createRequire} from "node:module";
import {readFileSync} from "node:fs";
import {hex} from "@scure/base";
import {finalizeEvent,verifyEvent} from "nostr-tools/pure";
import {encrypt as legacyFixture} from "nostr-tools/nip04";
import {failure} from "../fixture.mjs";
import {balance} from "../../../src/wallet.js";
import {collect, methods, now, pair, revoke, sha} from "./account.mjs";
import {connect} from "./client.mjs";
import {lab} from "./lab.mjs";
import {Local, loseNextReply, metrics} from "./relay.mjs";
import {info, listen, pairingUri, response} from "./service.mjs";

globalThis.WebSocket = Local;
const require = createRequire(import.meta.url);
const {NWCClient} = require("@getalby/sdk");
const qr = require("qrcode"), reader = require("zxing-wasm/reader");
const quiet = {info(){},error(){},debug(){},warn(){}};
let stage = "wallet";

async function verifyPayment(reply, order, fee) {
    assert.equal(reply.fees_paid,fee);
    assert.equal(await sha(hex.decode(reply.preimage)),order.payment_hash);
}
async function roundTrip(value) {
    reader.prepareZXingModule({overrides:{
        wasmBinary:readFileSync(require.resolve("zxing-wasm/reader/zxing_reader.wasm")),
    }});
    const image = await qr.toBuffer(value,{scale:7});
    const [read] = await reader.readBarcodes(new Uint8Array(image));
    assert.equal(read?.text,value);
    return read.text;
}
async function run(network) {
    const wallet = await lab(process.argv[2]);
    const {config,rpc,snapshot} = wallet;
    const wires = [];
    let sdk;
    try {
        stage = "pairing";
        const a = await pair(wallet.session,{budget:20000,expires:now()+500});
        const b = await pair(wallet.session,{budget:50000,expires:now()+500});
        const restricted = await pair(wallet.session,{budget:0,expires:now()+500,permissions:["get_info","get_balance"]});
        for (const grant of [a,b,restricted]) wires.push((await listen(wallet,grant.id)).wire);
        assert.notEqual(a.id,b.id);
        const status = await info(wallet,b.id);
        assert(verifyEvent(status) && status.pubkey === b.id && status.kind === 13194);
        assert.deepEqual(status.tags,[["encryption","nip44_v2"],["extensions","05"]]);
        stage = "independent SDK QR";
        sdk = new NWCClient({nostrWalletConnectUrl:await roundTrip(pairingUri(a)),logger:quiet});
        const details = await sdk.getInfo();
        assert.deepEqual(details.methods,methods);
        assert.match(details.pubkey,/^0[23][0-9a-f]{64}$/);
        assert.equal(details.block_height,0);
        assert.match(details.block_hash,/^[0-9a-f]{64}$/);
        assert(!details.notifications);
        assert.equal((await sdk.getBalance()).balance,256000);
        stage = "SDK incoming";
        const bill = await sdk.makeInvoice({amount:1000,description:"one"});
        const credit = await collect(wallet.session,config,rpc,bill.payment_hash);
        assert.deepEqual(credit,{kind:"credited",sats:1});
        const credited = await sdk.lookupInvoice({invoice:bill.invoice});
        assert.equal(credited.state,"settled");
        await verifyPayment(credited,bill,0);
        stage = "SDK outgoing";
        const first = await rpc({op:"order",msat:1000});
        const result = await sdk.payInvoice({invoice:first.invoice});
        await verifyPayment(result,first,1000);
        assert.deepEqual(await sdk.payInvoice({invoice:first.invoice}),result);
        assert.equal((await sdk.listTransactions({})).transactions.length,2);
        assert.equal((await sdk.getBalance()).balance,255000);
        console.log("PASS SDK all six methods, disposable QR, shared credit, proof and exact fees");

        stage = "independent wire client";
        let client = await connect(pairingUri(b));
        wires.push(client.wire);
        assert.deepEqual(client.advertised.content.split(" "),methods);
        const readClient = await connect(pairingUri(restricted));
        wires.push(readClient.wire);
        assert.equal(readClient.advertised.content,"get_info get_balance");
        assert.equal(readClient.advertised.tags.length,1);
        assert.equal((await readClient.call("pay_invoice",{invoice:first.invoice})).error.code,"RESTRICTED");
        const ok = async (method,params={}) => {
            const reply = await client.call(method,params);
            assert.equal(reply.result_type,method);
            assert.equal(reply.error,null);
            return reply.result;
        };
        assert.deepEqual((await ok("get_info")).methods,methods);
        assert.equal((await ok("get_balance")).balance,255000);
        assert.equal((await client.call("lookup_invoice",{payment_hash:first.payment_hash})).error.code,"NOT_FOUND");
        assert.equal((await client.call("pay_invoice",{invoice:first.invoice})).error.code,"RESTRICTED");
        stage = "creation response lost";
        const request = client.request("make_invoice",{amount:21000,description:"two"});
        const normal = wallet.rpc;
        let dropped = false;
        wallet.rpc = async args => {
            const result = await normal(args);
            if (args.op === "make") {
                dropped = true;
                throw new Error("lost invoice creation reply");
            }
            return result;
        };
        assert.equal((await client.send(request)).error.code,"INTERNAL");
        assert(dropped);
        wallet.rpc = normal;
        await wallet.reopen();
        const pending = (await client.send(request)).result;
        assert.equal(pending.amount,21000);
        assert.deepEqual((await client.send(request)).result,pending);
        assert.equal((await snapshot()).calls.created,3);
        const waiting = await ok("lookup_invoice",{invoice:pending.invoice});
        assert.equal(waiting.state,"pending");
        assert.equal(waiting.preimage,undefined);
        assert.equal((await ok("list_transactions")).transactions.length,0);
        assert.equal((await ok("list_transactions",{unpaid:true})).transactions.length,1);
        await assertNoSelfPayment(client,pending);
        assert.deepEqual(await collect(wallet.session,config,rpc,pending.payment_hash),{kind:"credited",sats:21});

        stage = "lost NWC response";
        const second = await rpc({op:"order",msat:21000});
        const event = client.request("pay_invoice",{invoice:second.invoice,amount:21000});
        if (network) {
            await network.leaveUnread(client.wire,event,b.id);
        } else {
            loseNextReply();
            assert.equal(await client.send(event,true),null);
            for (let i=0;i<200 && !metrics.dropped;i++) await new Promise(resolve=>setTimeout(resolve,25));
            assert.equal(metrics.dropped,1);
        }
        const committed = await snapshot();
        assert.equal(committed.calls.dispatch,2);
        assert.equal(committed.calls.settled,2);
        assert.equal(committed.melts,2);
        assert.equal(committed.backing,254);
        assert.equal(committed.outstanding,254);
        assert.equal(committed.fees,0);
        await wallet.reopen();
        client.wire.close();
        client = await connect(pairingUri(b));
        wires.push(client.wire);
        const paid = (await client.send(event)).result;
        await verifyPayment(paid,second,1000);
        assert.deepEqual(await ok("pay_invoice",{invoice:second.invoice}),paid);
        assert.deepEqual(await snapshot(),committed);
        assert.equal((await ok("get_balance")).balance,254000);
        const found = await ok("lookup_invoice",{payment_hash:second.payment_hash,invoice:second.invoice});
        assert.equal(found.preimage,paid.preimage);
        assert.equal((await client.call("lookup_invoice",{payment_hash:first.payment_hash,
            invoice:second.invoice})).error.code,"NOT_FOUND");
        const all = await ok("list_transactions");
        assert.equal(all.total_count,2);
        const received = all.transactions.find(row => row.type === "incoming");
        await verifyPayment(received,pending,0);
        assert.equal(received.settled_at,(await rpc({op:"accepted",invoice:pending.invoice})).paid_at);
        assert(all.transactions[0].created_at>=all.transactions[1].created_at);
        for (const [i,item] of all.transactions.entries()) {
            const page = await ok("list_transactions",{offset:i,limit:1});
            assert.deepEqual(page.transactions,[item]);
            const filtered = await ok("list_transactions",{from:item.created_at,until:item.created_at,type:item.type});
            assert.equal(filtered.total_count,1);
        }
        assert.equal((await ok("list_transactions",{from:0,until:1})).total_count,0);
        console.log("PASS independent client all six methods, reopen, reconnect, lost issue and pay replies");

        stage = "negative terms and authorization";
        const invalid = async (method,params,code) => {
            const res = await client.call(method,params);
            assert.equal(res.result_type,method);
            assert.equal(res.error.code,code);
        };
        const before = await snapshot();
        await invalid("pay_invoice",{invoice:second.invoice,amount:21001},"OTHER");
        await invalid("pay_invoice",{invoice:second.invoice,amount:22000},"OTHER");
        for (const msat of [0,1001]) {
            const order = await rpc({op:"order",msat});
            await invalid("pay_invoice",{invoice:order.invoice},"OTHER");
            for (const amount of [0,1.5,1000,1001]) {
                await invalid("pay_invoice",{invoice:order.invoice,amount},"OTHER");
            }
        }
        await invalid("pay_invoice",{invoice:(await rpc({op:"order",msat:1000,expiry:0})).invoice},"PAYMENT_FAILED");
        const expired = await rpc({op:"order",msat:1000,expiry:60,age:120});
        await invalid("pay_invoice",{invoice:expired.invoice},"PAYMENT_FAILED");
        assert.equal((await snapshot()).calls.estimate,before.calls.estimate);
        await invalid("make_invoice",{amount:1001},"OTHER");
        await invalid("make_invoice",{amount:0},"OTHER");
        await invalid("make_invoice",{amount:1000,expiry:1},"NOT_IMPLEMENTED");
        await invalid("make_invoice",{amount:1000,description_hash:"invalid"},"OTHER");
        await invalid("list_transactions",{limit:1.5},"OTHER");
        await invalid("list_transactions",{from:4,until:3},"OTHER");
        await invalid("pay_keysend",{},"NOT_IMPLEMENTED");
        await invalid("pay_invoice",{invoice:(await rpc({op:"order",msat:255000})).invoice},"INSUFFICIENT_BALANCE");
        await invalid("pay_invoice",{invoice:(await rpc({op:"order",msat:26000})).invoice},"QUOTA_EXCEEDED");
        const after = await snapshot();
        assert.equal(after.melts,before.melts);
        assert.equal(after.calls.dispatch,2);
        assert.equal(after.calls.settled,2);
        assert.equal(after.backing,254);
        assert.equal(after.outstanding,254);
        console.log("PASS fixed terms, unsupported amountless, precision, budget, balance, pagination, restricted methods");
        stage = "authentication and availability";
        for (const tags of [[],[["encryption","nip04"]],[["encryption","unknown"]]]) {
            const denied = await client.call("get_info",{},[["p",b.id],...tags]);
            assert.equal(denied.error.code,"UNSUPPORTED_ENCRYPTION");
        }
        // Real legacy ciphertext belongs in this negative fixture only.
        // The observer can decrypt the error with v2. A v1-only peer cannot.
        const oldPayment = await rpc({op:"order",msat:1000});
        const checkpoint = (await wallet.session.read()).box.revision;
        const counts = await snapshot();
        for (const tags of [[],[["encryption","nip04"]]]) {
            const content = await legacyFixture(b.secret,b.id,
                JSON.stringify({method:"pay_invoice",params:{invoice:oldPayment.invoice}}));
            const legacy = finalizeEvent({kind:23194,created_at:now(),tags:[["p",b.id],...tags],content},b.secret);
            const denied = await client.send(legacy);
            assert.equal(denied.error.code,"UNSUPPORTED_ENCRYPTION");
            assert.equal(denied.result_type,"unknown");
        }
        assert.equal((await wallet.session.read()).box.revision,checkpoint);
        assert.deepEqual(await snapshot(),counts);
        console.log("PASS tagless and declared legacy ciphertext refused before quote or reservation");
        for (const extras of [[["p",b.id]],[["encryption","nip44_v2"]],
            [["expiration",String(now()-1)]],[["expiration","invalid"]]]) {
            const message = client.request("get_balance",{},[["p",b.id],["encryption","nip44_v2"],...extras]);
            assert.equal(await client.send(message,true),null);
        }
        const spoof = readClient.request("get_balance",{},[["p",b.id],["encryption","nip44_v2"]]);
        assert.equal(await response(wallet,b.id,spoof),undefined);
        assert.equal(await response(wallet,a.id,event),undefined);
        assert.equal(await response(wallet,b.id,{...event,content:"changed"}),undefined);
        // A fresh ID ensures refusal cannot be attributed to a duplicate.
        const changed = {...client.request("get_balance"),content:"changed"};
        assert.equal(await response(wallet,b.id,changed),undefined);
        if (network) {
            await network.refused(client.wire,changed);
        } else {
            assert.equal(await client.send(changed,true),null);
            assert.equal(metrics.rejected,1);
        }
        for (const phase of ["locked","background","closed","disconnected"]) {
            wallet.live = false;
            const prior = (await wallet.session.read()).box.revision;
            assert.equal(await client.send(client.request("get_balance"),true),null,phase);
            assert.equal((await wallet.session.read()).box.revision,prior);
        }
        wallet.live = true;
        await revoke(wallet.session,b.id);
        await wallet.reopen();
        assert.equal(await info(wallet,b.id),undefined);
        assert.equal(await client.send(event,true),null);
        assert.equal((await sdk.getBalance()).balance,254000);
        const final = await wallet.state();
        assert.equal(final.pending,null);
        assert.equal(balance(final),254);
        assert.deepEqual(await snapshot(),counts);
        console.log("PASS wallet and issuer 254 sats, two mock external sends charged one sat each");
        assert.equal(wallet.errors,0);
        console.log("PASS signer, correlation, encryption refusal, expiration, lifecycle flags, durable revocation");
    } finally {
        for (const socket of wires) socket.close();
        sdk?.close();
        await wallet.close().catch(e=>failure("close",e));
    }
}
async function assertNoSelfPayment(client,invoice) {
    const reply = await client.call("pay_invoice",{invoice:invoice.invoice});
    assert.equal(reply.error.code,"RESTRICTED");
}
let network;
try {
    if (process.argv[3] === "--nak") {
        stage = "independent loopback relay";
        const {loopback} = await import("./loopback.mjs");
        network = await loopback();
    }
    stage = "wallet";
    await run(network);
    network?.verify();
} catch (error) {
    failure(stage,error);
} finally {
    await network?.close();
}
