// Disposable issuer and packaged UI only. All funding happens before
// measuring the private round trip. Do not print token or wallet contents.
import assert from "node:assert/strict";
import {getEncodedToken} from "@cashu/cashu-ts";
import {parseDirectRequest} from "../src/direct-cashu.js";
import {forSdk} from "../src/amounts.js";

export async function checkLegacyOnly({first,recipient,view,click,until,text,rpc}) {
    const before = await rpc({op:"snapshot"});
    await until(async()=>await text(first,"balance")==="0" &&
        (await text(first,"internal-balance")).includes("21 other sats excluded"));
    await view(first,"send");
    await first.fill("#address",recipient);
    await first.fill("#address-amount","1");
    await click(first,"review-address");
    await until(async()=>(await text(first,"status")).includes("could not be completed") &&
        await first.isEnabled("#review-address"));
    assert(!await first.isVisible("#confirm-direct") && !await first.isVisible("#confirm-payment"));
    assert.deepEqual(await rpc({op:"snapshot"}),before);
}

export async function addPrincipal(context) {
    const {first,second,mint,relay,view,click,until,text,rpc} = context;
    await checkLegacyOnly(context);
    assert((await text(first,"internal-balance")).includes("No verified zero-rate output keyset"));
    const before = await rpc({op:"snapshot"});
    assert.deepEqual([before.backing,before.outstanding,before.fees,before.swaps],[21,21,0,0]);
    const request = await first.inputValue("#request");
    const {spendingKey} = parseDirectRequest(request,{mint,deliveryRelay:new URL(relay).href});
    const locked = await rpc({op:"principal",recipient:spendingKey});
    const token = getEncodedToken({mint,unit:"sat",proofs:locked.map(forSdk)});
    const funded = await rpc({op:"snapshot"});
    assert.deepEqual([funded.backing,funded.outstanding,funded.fees,funded.swaps],[22,22,0,0]);
    assert.equal(funded.calls.created,2);
    assert.equal(funded.calls.issued,1);
    async function present(page,notice) {
        await view(page,"receive");
        if (!await page.isVisible("#token")) await page.click("#manual-claim summary");
        await page.fill("#token",token);
        await click(page,"import");
        await until(async()=>(await text(page,"status")).startsWith(notice) && await page.isEnabled("#import"));
        assert.equal(await page.inputValue("#token"),"");
    }
    await present(second,"Import refused");
    assert.deepEqual(await rpc({op:"snapshot"}),funded);
    assert.equal(await second.locator("#activity-list li").count(),0);
    await present(first,"Credited 1 sats.");
    await until(async()=>await text(first,"balance")==="1" &&
        await text(first,"internal-balance")==="21 other sats excluded. No automatic conversion.");
    await present(first,"Already imported. Added 0 sats.");
    assert.equal(await first.locator("#activity-list li").count(),1);
    const baseline = await rpc({op:"snapshot"});
    assert.deepEqual(baseline,{...funded,swaps:1});
    console.log("PASS 21 old sats held, separate 1 sat locked funding, wrong owner refused and replay 0");
    return baseline;
}
