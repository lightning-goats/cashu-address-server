// Development-only backup checks. The wallet receives encrypted files and
// unlocks them locally. Never return plaintext wallet state to the test host.
import {strict as assert} from "node:assert";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {setTimeout as pause} from "node:timers/promises";
import {build} from "esbuild";

const digest = value=>createHash("sha256").update(value).digest("hex");
const view = (page,id)=>page.evaluate(v=>{ location.hash=v; },id);

// Test the original download while the one-use grant is live, and the
// re-encrypted state before accepting any restored profile. The probe
// returns only a boolean. Disconnection alone cannot prove revocation.
async function verifyAccess(page,config,password,original) {
    const checker=(await build({stdin:{contents:`
        import {unlockVault} from "./vault.js";
        window.checkAccess=async({config,password,saved})=>{
            const session=await unlockVault(config,password);
            const {box,state}=await session.read();
            if (!saved) return state.restoreCheck===true && !("agentAccess" in state);
            const access=state.agentAccess, grant=access?.grant;
            return JSON.stringify(box)===saved && access?.wallet===box.id &&
                !state.pending && grant?.recipient.address==="first@lightning-goats.com" &&
                grant.amount===1 && grant.fee===0 && !grant.used && !grant.revoked &&
                !grant.quote && Date.now()<grant.expires && grant.expires<=access.expires;
        };
    `,resolveDir:process.cwd()+"/wallet/src"},bundle:true,write:false})).outputFiles[0].text;
    const probe=await page.context().newPage();
    try {
        await probe.goto(new URL("/new",page.url()).href);
        await probe.addScriptTag({content:checker});
        const saved=original && Buffer.from(original,"base64").toString();
        assert(await probe.evaluate(input=>window.checkAccess(input),{config,password,saved}));
    } finally {
        await probe.close();
    }
}

export async function download(page) {
    await view(page,"settings");
    const [file]=await Promise.all([page.waitForEvent("download"),page.locator("#download").click()]);
    const data=readFileSync(await file.path());
    await file.delete();
    const box=JSON.parse(data);
    assert(box.ciphertext && !box.state && !box.proofs && !box.agentAccess);
    return data.toString("base64");
}

export async function downloadWithGrant(page,password,mint) {
    const original=await download(page);
    const {owner}=JSON.parse(Buffer.from(original,"base64").toString());
    await verifyAccess(page,{owner,mint,multipleAccounts:true},password,original);
    return original;
}

export async function freezePair({wallets,stale,references,rpc,click,text}) {
    const {pages,passwords,routes}=wallets;
    const current=[], bindings=[];
    assert.equal(stale.length,2);
    for (const [i,page] of pages.entries()) {
        assert.equal(await text(page,"balance"),i?"0":"15");
        assert.equal(digest(await page.inputValue("#request")),digest(routes[i]));
        bindings.push(await text(page,"agent-binding"));
        current.push(await download(page));
        assert.notEqual(current[i],stale[i]);
        await click(page,"lock");
        await page.waitForSelector("#open");
        await page.context().close();
    }
    assert.equal(new Set(bindings).size,2);
    assert(bindings.every(value=>/^[a-f0-9]{64}$/.test(value)));
    await rpc({op:"checkpoint",current,stale,routes:routes.map(digest),references,bindings,passwords});
}

export async function restorePairs({owners,mint,origin,backup,rpc,until,click,text,count,trace,
    errors,gifts,lookups,fresh,stageAt}) {
    async function restore(label,files,balances) {
        const pages=await fresh();
        for (const [i,page] of pages.entries()) {
            stageAt(label+" restore "+i);
            await page.goto(origin+"/#settings");
            await click(page,"select-owner");
            await page.fill("#passphrase",backup.passwords[i]);
            await page.setInputFiles("#backup-file",{name:"wallet.caswallet",mimeType:"application/json",
                buffer:Buffer.from(files[i],"base64")});
            await click(page,"restore-button");
            await page.waitForSelector("#restore-proof-check");
            await view(page,"settings");
            await page.waitForSelector("#agent-connect");
            assert.equal(await text(page,"agent-state"),"Disconnected");
            assert(!await page.isVisible("#agent-revoke") && !await page.isVisible("#agent-disconnect"));
            assert.equal(await text(page,"agent-binding"),backup.bindings[i]);
            assert.equal(digest(await page.inputValue("#request")),backup.routes[i]);
            await verifyAccess(page,{owner:owners[i],mint,multipleAccounts:i===1},backup.passwords[i]);
            stageAt(label+" proof states "+i);
            await click(page,"check-restored-proofs");
            await until(async()=>!await page.isVisible("#restore-proof-check") &&
                await text(page,"balance")===String(balances[i]));
            assert((await text(page,"status")).includes("Removed "+(label==="stale"?1:0)+" spent"));
            if (label!=="stale") {
                assert.deepEqual(await page.locator("#activity-list code").allTextContents(),backup.references);
                assert(!await page.isVisible("#pending-balance"));
            }
        }
        await rpc({op:"verified",phase:label});
        return pages;
    }
    async function lock(pages) {
        for (const page of pages) {
            await view(page,"settings");
            await click(page,"lock");
            await page.waitForSelector("#open");
            await page.context().close();
        }
    }
    const stale=await restore("stale",backup.stale,[14,0]);
    await lock(stale);
    // Both browser profiles use the same source address. Leave headroom
    // for two automatic handshake pairs and CORS OPTIONS in the next pair.
    await pause(22000);
    console.log("PASS both stale backups removed spent inputs and the guest's unused return authority");
    const current=await restore("current",backup.current,[15,0]);
    stageAt("original owners sign manual list on reconstructed CAS");
    for (const [i,page] of current.entries()) {
        // The independent account bucket permits 12 requests per minute.
        // Allow for OPTIONS and POST for each new signed challenge and URL.
        if (i) await pause(21000);
        await view(page,"receive");
        await click(page,"load-payments");
        await until(async()=>await page.locator("#address-payments li").count()===i+1);
        assert.equal(count(i,"inbox",200),1);
    }
    const guest=current[1];
    stageAt("claim ordinary and zap under the historical wallet lock");
    const claims=guest.locator("#address-payments button");
    assert.equal(await claims.count(),2);
    for (const sats of [15,30]) {
        await pause(21000);
        await claims.first().click();
        await until(async()=>await text(guest,"balance")===String(sats) &&
            await claims.count()===(sats===15?1:0));
    }
    assert.equal(count(1,"export",200),2);
    await rpc({op:"verified",phase:"claiming"});
    const final=[];
    for (const page of current) final.push(await download(page));
    await lock(current);
    await pause(22000);
    const closed=await restore("final",final,[15,30]);
    for (const [i,page] of closed.entries()) {
        assert.equal(await page.locator("#activity-list li").count(),i?4:3);
    }
    await lock(closed);
    assert.equal(gifts.size,0);
    assert.deepEqual(lookups,[]);
    assert.deepEqual(errors,[]);
    assert(count(1,"session",401)>0);
    assert.equal(count(1,"session",200),0);
    assert.equal(count(1,"poll",200),0);
    assert.equal(count(1,"export",200),2);
    assert.equal(count(0,"export",200),0);
    assert(!trace.some(([i,m,s])=>s>=400 && !(i===1 && m==="session" && s===401) &&
        !(i===0 && m==="export" && s===409)));
    console.log("PASS six fresh profile restores, both original wallet routes and Direct references, no fresh delivery or spend grant");
}
