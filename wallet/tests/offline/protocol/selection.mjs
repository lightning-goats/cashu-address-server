import assert from "node:assert/strict";
import {newWallet,receiveRequest} from "../../../src/wallet.js";
import {reviewCashuSend} from "../../../src/cashu-send.js";
import {findDirectRecipient} from "../../../src/direct-cashu.js";
import {failure} from "../fixture.mjs";
import {choose,recheck} from "../route.mjs";
import {lab} from "./lab.mjs";

let stage = "setup";
async function check(mode) {
    const wallet = await lab(process.argv[2],mode);
    try {
        const cas = "https://wallet.example.org";
        const address = "disposable@wallet.example.org";
        const relay = "wss://relay.invalid/";
        const config = {...wallet.config,cas,relay,deliveryRelay:relay,directCashu:true};
        const recipient = newWallet();
        const direct = receiveRequest(recipient,config);
        let directory = direct;
        let lookups = 0;
        globalThis.fetch = (url,options) => {
            if (url.origin === config.mint) return wallet.http(url,options);
            assert.equal(url.href,cas+"/api/v1/direct-cashu/disposable");
            lookups++;
            if (typeof directory === "number") return Response.json({}, {status:directory});
            return Response.json({address,direct_request:directory});
        };
        const {session,rpc,snapshot} = wallet;
        const before = await snapshot();
        const revision = (await session.read()).box.revision;
        const external = {address,amount:1,maximum:2};
        const intent = {address,amount:1,method:"address",external};
        const plan = overrides => choose(session,config,{...intent,...overrides});
        const order = await rpc({op:"order",msat:1000});
        stage = "invoice priority";
        for (const method of ["address","pay_invoice"]) {
            const prepared = await plan({method,invoice:order.invoice});
            assert.equal(prepared.kind,"invoice-review");
            assert.equal(prepared.payment.paymentHash,order.payment_hash);
        }
        await assert.rejects(plan({method:"pay_invoice"}),/requires an invoice/);
        await assert.rejects(plan({invoice:""}));
        await assert.rejects(plan({invoice:order.invoice,amount:2}));
        for (const options of [{zap:true},{requiresInvoice:true}]) {
            assert.equal((await plan(options)).kind,"invoice-required");
        }
        for (const options of [{submitted:true},{uncertain:true},{uncertain:true,invoice:order.invoice}]) {
            assert.equal((await plan(options)).kind,"reconcile");
        }
        assert.equal(lookups,0);
        stage = "address and fees";
        for (const amount of [1,21,100]) {
            const prepared = await plan({amount});
            if (mode === "old") {
                const {mint,...destination} = await findDirectRecipient(address,config);
                assert.equal(mint,config.mint);
                const swap = await reviewCashuSend(session,config,amount,destination);
                assert.deepEqual([swap.pending.fees,swap.recipientFee],[1,1]);
                assert.equal(prepared.kind,"hold-fees");
            } else {
                assert.equal(prepared.kind,"direct");
                const again = () => recheck(session,config,{...intent,amount},prepared);
                assert.equal(await again(),prepared.swap);
                directory = receiveRequest(newWallet(),config);
                await assert.rejects(again(),/Review required/);
                directory = direct;
            }
        }
        stage = "fallback and uncertainty";
        assert.equal((await plan({directAbsent:true})).kind,"hold");
        for (directory of [503,"invalid",receiveRequest(recipient,{...config,relay:"wss://different.invalid/"})]) {
            await assert.rejects(plan({}));
        }
        directory = 404;
        assert.equal((await plan({})).kind,"hold");
        for (const grant of [null,{...external,maximum:0},{...external,amount:2},{...external,address:"changed"}]) {
            assert.equal((await plan({directAbsent:true,external:grant})).kind,"review-cost");
        }
        assert.deepEqual(await plan({directAbsent:true}),{kind:"external-quote-only",maximum:2});
        assert.equal((await session.read()).box.revision,revision);
        assert.deepEqual(await snapshot(),before);
        console.log("PASS",mode === "old" ? "old sender and recipient fees held" : "zero-fee direct preferred",
            "1/21/100, invoice and zap preserved, fallback requires absence and approval, no execution");
    } finally { await wallet.close(); }
}
for (const mode of ["invoice","old"]) {
    try { await check(mode); }
    catch (error) { failure(stage,error); break; }
}
