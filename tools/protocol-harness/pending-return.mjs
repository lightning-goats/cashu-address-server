// Only used with disposable signers, wallets and an isolated issuer.
// Neither the operation nor a receipt reference leaves the private workspace.
import {strict as assert} from "node:assert";

export async function reserveReturn({writer,read,click,until,text,second,delivery}) {
    const call=async(name,args={})=>{
        const reply=await writer.callTool({name,arguments:args});
        assert(!reply.isError);
        assert.deepEqual(reply.structuredContent,JSON.parse(reply.content[0].text));
        return reply.structuredContent;
    };
    const deny=async(name,args)=>assert((await writer.callTool({name,arguments:args})).isError);
    const request={request_id:crypto.randomUUID(),address:"first@lightning-goats.com",amount_sat:1};
    const review=await call("prepare_payment",request);
    assert.deepEqual([review.status,review.address,review.method,review.debit_sat,review.expected_credit_sat,review.fee_sat],
        ["reviewed",request.address,"direct_cashu",1,1,0]);
    const op={operation_id:review.operation_id};
    delivery.lose=1;
    const result=await call("execute_payment",op);
    assert.equal(delivery.lose,undefined);
    assert.deepEqual(result,{...op,status:"reserved",method:"direct_cashu",amount_sat:1,fee_sat:0});
    assert.deepEqual(await read("payment_status",op),result);
    assert.equal((await call("wallet_info")).allowance,"used");
    await deny("prepare_payment",{...request,request_id:crypto.randomUUID()});
    const balance=await read("wallet_balance");
    assert.deepEqual([balance.spendable_sat,balance.reserved_sat,balance.pending_operation],[0,1,true]);
    await click(second,"agent-revoke");
    await until(async()=> (await text(second,"agent-state")).includes("Read only"));
    await deny("execute_payment",op);
    assert.deepEqual(await read("payment_status",op),result);
    assert.equal(delivery.publications.length,0);
    return op.operation_id;
}

export async function releaseReturn({current,backup,delivery,click,until,text,stageAt}) {
    const [first,second]=current;
    stageAt("manual delivery of the recovered committed return");
    assert.equal(delivery.stored.size,0);
    assert.equal(delivery.publications.length,0);
    await second.evaluate(()=>{location.hash="send";});
    await click(second,"retry-direct");
    await until(async()=>await text(first,"balance")==="15" && delivery.stored.size===1);
    await click(second,"retry-direct");
    await until(async()=>await second.isEnabled("#retry-direct"));
    assert.equal(delivery.publications.length,2);
    assert.equal(delivery.publications[0],delivery.publications[1]);
    assert.equal(delivery.stored.size,1);
    assert.equal(backup.references.length,1);
    const ref=await first.locator("#activity-list code").first().textContent();
    assert.match(ref,/^[0-9a-f]{32}$/);
    assert.notEqual(ref,backup.references[0]);
    backup.references.unshift(ref);
    for (const page of current) {
        assert.equal(await text(page,"balance"),page===first?"15":"0");
        assert.deepEqual(await page.locator("#activity-list code").allTextContents(),backup.references);
        const row=await page.locator("#activity-list li").first().textContent();
        assert(row.startsWith(page===first?"Received 1 sats":"Sent 1 sats"));
        assert(row.includes("Direct Cashu") && row.includes("0 sats fee"));
        assert(!await page.isVisible("#pending-balance"));
        assert.equal(await text(page,"agent-state"),"Disconnected");
    }
    console.log("PASS one restored original return, two identical publications, one spendable sat, same histories");
}
