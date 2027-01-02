// Extra ordinary wallet sends after the private one-sat return. The
// browser goes offline by locking and unloading the recipient page.
import {strict as assert} from "node:assert";
import {createHash} from "node:crypto";
import {setTimeout as pause} from "node:timers/promises";

export class Delivery {
    stored=new Map();
    publications=[];
    lose=undefined;

    record(event,raw) {
        this.publications.push(createHash("sha256").update(raw).digest("hex"));
        this.stored.set(event.id,event);
    }

    drop(index) {
        if (index!==this.lose) return false;
        this.lose=undefined;
        return true;
    }
}

export async function sendBothWays({delivery,wallets,references,rpc,until,click,text,gifts,subscriptions,
    trace,lookups,errors,stageAt}) {
    const {pages,open}=wallets;
    const balances=[120,0], addresses=["first@lightning-goats.com","second@lightning-goats.com"];
    const {publications,stored}=delivery;
    const view=(page,id)=>page.evaluate(hash=>{location.hash=hash;},id);
    const lock=async page=>{
        await view(page,"settings");
        await click(page,"lock");
        await page.waitForSelector("#open");
        // Leave the document entirely so open() checks a fresh HTTPS
        // response and the matching content security policy on reentry.
        await page.goto("about:blank");
    };
    const verify=async()=>{
        for (const [i,page] of pages.entries()) {
            // Disconnect starts a new asynchronous zero-rate status check.
            // Only compare the final spendable value for this render.
            await until(async()=>await text(page,"balance")===String(balances[i]));
            assert(!await page.isVisible("#pending-balance"));
            assert.deepEqual(await page.locator("#activity-list code").allTextContents(),references);
            assert.equal(await text(page,"agent-state"),"Disconnected");
        }
    };

    assert.equal(gifts.size,2);
    assert.equal(references.length,2);
    stageAt("check both unlocked profiles after agent revocation");
    await verify();
    await rpc({op:"delivery-start"});
    let leg=0;
    for (const amount of [1,21,100]) {
        const transfers=amount===100 ? [[0,100],[1,1],[0,1],[1,100]] : [[0,amount],[1,amount]];
        for (const [i,sats] of transfers) {
            const j=1-i, sender=pages[i], recipient=pages[j];
            const start=lookups.length;
            stageAt("offline recipient "+sats+" leg "+leg);
            await lock(recipient);
            await until(()=>subscriptions.size===1);
            await view(sender,"send");
            await sender.fill("#address",addresses[j]);
            await sender.fill("#address-amount",String(sats));
            await click(sender,"review-address");
            await sender.waitForSelector("#confirm-direct");
            assert.equal(await text(sender,"direct-address"),addresses[j]);
            for (const [id,n] of [["direct-total",sats],["direct-net",sats],["direct-fee",0]]) {
                assert.equal(await text(sender,id),String(n));
            }
            stageAt("sender committed and reply lost "+leg);
            delivery.lose=i;
            await click(sender,"confirm-direct");
            await sender.waitForSelector("#send-check");
            assert.equal(delivery.lose,undefined);
            assert((await text(sender,"pending-balance")).includes("reserved"));
            assert(!await sender.isVisible("#review-address"));
            const alias=addresses[j].split("@")[0];
            assert.deepEqual(lookups.slice(start),[[i,alias],[i,alias]]);
            assert.equal(stored.size,leg);
            await lock(sender);
            await until(()=>subscriptions.size===0);

            // Pace new signed browser sessions within the unmodified
            // packaged nginx limits, including their CORS preflights.
            await pause(22000);
            stageAt("restore sender and retry same gift "+leg);
            await open(i);
            await view(sender,"send");
            await click(sender,"send-check");
            balances[i]-=sats;
            await until(async()=>stored.size===leg+1 && await text(sender,"balance")===String(balances[i]));
            const reference=await sender.locator("#activity-list code").first().textContent();
            assert.match(reference,/^[a-f0-9]{32}$/);
            assert(!references.includes(reference));
            references.unshift(reference);
            await click(sender,"retry-direct");
            await until(async()=>await sender.isEnabled("#retry-direct"));
            assert.equal(stored.size,leg+1);
            assert.equal(publications.length,2*(leg+1));
            assert.equal(publications.at(-1),publications.at(-2));
            assert.equal(new Set(publications).size,leg+1);
            await rpc({op:"delivery-check",step:leg*2+1});

            stageAt("recipient committed and reply lost "+leg);
            delivery.lose=j;
            await open(j);
            await until(async()=>delivery.lose===undefined &&
                (await text(recipient,"pending-balance")).includes("expected"));
            await lock(recipient);
            await pause(22000);
            stageAt("recover recipient and compare references "+leg);
            await open(j);
            balances[j]+=sats;
            await until(async()=>await text(recipient,"balance")===String(balances[j]));
            await verify();
            if (amount===100 && sats===1) {
                assert.deepEqual(balances,i?[21,99]:[20,100]);
                console.log("PASS change checkpoint, fixed and guest spendable",...balances);
            }
            for (const page of pages) {
                const row=await page.locator("#activity-list li").first().textContent();
                assert(row.includes("Direct Cashu") && row.includes("0 sats fee"));
                assert(row.startsWith((page===sender?"Sent ":"Received ")+sats+" sats"));
            }
            await rpc({op:"delivery-check",step:leg*2+2});
            leg++;
        }
        assert.deepEqual(balances,[120,0]);
        console.log("PASS ordinary Send both ways",amount,amount===1?"sat":"sats",
            "same two vaults, identical retries, balances 120/0");
    }
    assert.equal(gifts.size,10);
    assert.equal(stored.size,8);
    assert.equal(references.length,10);
    assert.equal(lookups.length,22);
    assert.deepEqual(errors,[]);
    assert(!trace.some(([i,m,s])=>s>=400 && !(i===1 && m==="session" && s===401) &&
        !(i===0 && m==="export" && s===409)));
    console.log("PASS 10 matching references including private round trip, 8 offline deliveries, no new allowance");
}
