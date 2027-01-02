// Run with normal Chromium CORS, packaged CAS routes, a local TLS PWA
// and two real SDK clients. All identities and funding are disposable.
import {strict as assert} from "node:assert";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {SignJWT,generateKeyPair,exportJWK} from "jose";
import {authorizationFixture} from "./test-oauth.mjs";
import {stagedGateway,pythonClient} from "./test-gateway.mjs";
import {createHash,X509Certificate} from "node:crypto";
import {readFileSync} from "node:fs";
import {walletOrigin, checkCache, retireWorker} from "./pilot-assets.mjs";
import {setTimeout as pause} from "node:timers/promises";
import {build} from "esbuild";
import {chromium} from "playwright";
import {verifyEvent} from "nostr-tools/pure";
import {inheritedMint} from "./test-recovery.mjs";
import {download, downloadWithGrant, freezePair, restorePairs} from "./historical-wallets.mjs";
import {Delivery,sendBothWays} from "./full-value.mjs";
import {reserveReturn} from "./pending-return.mjs";
import {relayEdge} from "./relay-edge.mjs";
import {observeRelay} from "./observe-relay.mjs";
import {failure} from "../tests/offline/fixture.mjs";

const [url,cert] = process.argv.slice(2);
const {rpc,close} = inheritedMint(Number(process.env.CAS_TEST_COUPLED_FD));
const cas = "https://lightning-goats.com";
const mint = "https://mint.lightning-goats.com";
const origin = "https://wallet.lightning-goats.com";
const relay = "wss://relay.example.com";
const receipts=Number(process.env.CAS_TEST_INBOX_RECEIPTS);
const both=process.env.CAS_TEST_INBOX_BOTH==="yes";
const interrupted=process.env.CAS_TEST_INTERRUPT_RETURN==="yes";
assert([1,8,54].includes(receipts));
const automaticSats=receipts*15;
const deferrals=receipts===54 ? 4 : 0;
let delivery;
let throttled=false;
let assets, dropClaim=false;
const host = "wallet-agent.example.invalid";
const click = (page,id) => page.locator("#"+id).click();
const text = (page,id) => page.locator("#"+id).textContent();
const until = async (condition, timeoutMs=18000) => {
    const deadline=Date.now()+timeoutMs;
    while (Date.now()<deadline) {
        if (await condition()) return;
        await pause(100);
    }
    throw Error("expected transition missing");
};
const errors = [], trace = [], lookups = [];
const subscriptions = new Map(), gifts = new Set();

function relaySocket(ws) {
    const send = frame=>ws.send(JSON.stringify(frame));
    const replay=(sub,value)=>{
        if (value.tags.some(([tag,p])=>tag==="p"&&sub.allowed.includes(p))) {
            sub.send(["EVENT",sub.id,value]);
            sub.send(["EVENT",sub.id,value]);
        }
    };
    ws.onClose(()=>subscriptions.delete(ws));
    ws.onMessage(raw=>{
        const [method,value,filter]=JSON.parse(raw);
        if (method==="REQ") {
            assert.deepEqual(filter.kinds,[1059]);
            const sub={send,id:value,allowed:filter["#p"]};
            subscriptions.set(ws,sub);
            if (delivery) for (const event of delivery.stored.values()) replay(sub,event);
            send(["EOSE",value]);
        } else if (method==="EVENT") {
            assert(value.kind===1059 && verifyEvent(value));
            gifts.add(value.id);
            delivery?.record(value,raw);
            for (const sub of subscriptions.values()) replay(sub,value);
            send(["OK",value.id,true,""]);
        } else if (method==="CLOSE") subscriptions.delete(ws);
        else errors.push("unexpected relay method");
    });
}
let browser, gateway, oauth, reader, writer, edge,observer,stage="start";

const count=(index,method,status)=>trace.filter(([i,m,s])=>i===index&&m===method&&s===status).length;

async function profiles(owners,empty=false) {
    const starter = (await build({stdin:{contents:
        "import {newWallet,receiveRequest,receiveFingerprint} from './wallet.js';import {createVault} from './vault.js';"+
        "window.createRoute=async(c,p)=>{const s=newWallet();await createVault(c,p,s);return [receiveRequest(s,c),await receiveFingerprint(s)]};",
        resolveDir:process.cwd()+"/wallet/src"},bundle:true,write:false})).outputFiles[0].text;
    const trusted=[cert,"server.crt"].map(file=>{
        const spki = new X509Certificate(readFileSync(file)).publicKey.export({type:"spki",format:"der"});
        return createHash("sha256").update(spki).digest("base64");
    }).join(",");
    browser ??= await chromium.launch({headless:true,executablePath:process.env.CAS_CHROMIUM,
        args:["--disable-background-networking","--host-resolver-rules=MAP lightning-goats.com "+
            new URL(url).host+", MAP wallet.lightning-goats.com "+assets.authority+
            (edge?", MAP relay.example.com "+edge.authority:"")+
            (gateway?", MAP "+host+" "+gateway.authority:"")+", MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            "--ignore-certificate-errors-spki-list="+trusted]});
    const pages=[], routes=[], passwords=[], fingers=[];
    for (const [index,owner] of owners.entries()) {
        stage=(empty?"empty restore profile ":"vault creation ")+index;
        const context=await browser.newContext({serviceWorkers:"allow",
            viewport:index?{width:390,height:840}:{width:1280,height:900}});
        await context.grantPermissions(["local-network-access"],{origin});
        if (!edge) await context.routeWebSocket(relay+"/**",relaySocket);
        await context.route("**/*",async route=>{
            const req=route.request(), u=new URL(req.url());
            try {
                if (u.origin===origin) return route.continue();
                if (u.origin===cas && /^\/api\/v1\/direct-cashu\/(first|second)$/.test(u.pathname)) {
                    assert.equal(req.method(),"GET");
                    lookups.push([index,u.pathname.split("/").at(-1)]);
                    return route.continue();
                }
                if (u.origin===cas && /^\/api\/v1\/inbox(\/automatic)?(\/(challenge|session|poll|export))?$/.test(u.pathname)) {
                    if (deferrals && !throttled && index===0 && req.method()==="POST" &&
                        u.pathname==="/api/v1/inbox/automatic/export" && count(0,"export",409)===1) {
                        throttled=true;
                        return route.fulfill({status:429,headers:{"access-control-allow-origin":origin},body:""});
                    }
                    return route.continue();
                }
                if (u.origin===mint && /^\/v1\/(info|keys|keysets|keys\/[a-f0-9]+|swap|restore|checkstate)$/.test(u.pathname)) {
                    const headers={"access-control-allow-origin":origin,"access-control-allow-methods":"GET, POST",
                        "access-control-allow-headers":"content-type"};
                    if (req.method()==="OPTIONS") return route.fulfill({status:204,headers});
                    const data=await rpc({op:"http",wallet:index,method:req.method(),path:u.pathname,body:req.postDataJSON()});
                    if (u.pathname==="/v1/swap" && delivery?.drop(index)) return route.fulfill({status:502,json:{},headers});
                    if (index===1 && dropClaim && u.pathname==="/v1/swap") {
                        dropClaim=false;
                        return route.fulfill({status:502,json:{},headers});
                    }
                    return route.fulfill({json:data,headers});
                }
                errors.push("unexpected request");
            } catch { errors.push("request failed"); }
            return route.abort();
        });
        const page=await context.newPage();
        observer?.attach(page,index);
        page.setDefaultTimeout(10000);
        page.on("pageerror",()=>errors.push("page"));
        page.on("response",response=>{
            const u=new URL(response.url());
            if (u.origin!==cas || response.request().method()!=="POST") return;
            const label=u.pathname.split("/").at(-1);
            trace.push([index,["session","challenge","inbox","export","poll"].includes(label)?label:"unknown",response.status()]);
            if (deferrals && index===0 && label==="poll") {
                console.log("Automatic poll",count(0,"poll",200),"exports",count(0,"export",200));
            }
            if (deferrals && index===0 && label==="export" &&
                (response.status()!==200 || count(0,"export",200)%10===0)) {
                console.log("Automatic inbox totals",count(0,"export",200),"exported",
                    count(0,"export",409),"deferred",count(0,"export",429),"throttled");
            }
        });
        await page.exposeFunction("signFixture",event=>rpc({op:"sign",index,event}));
        await page.addInitScript(key=>{
            window.nostr={getPublicKey:async()=>key,signEvent:event=>window.signFixture(event)};
        },owner);
        if (empty) {
            pages.push(page);
            continue;
        }
        await page.goto(origin+"/new");
        await page.addScriptTag({content:starter});
        const password=crypto.randomUUID();
        const [route,finger]=await page.evaluate(({config,password})=>window.createRoute(config,password),
            {config:{owner,mint,relay:new URL(relay).href,multipleAccounts:index===1},password});
        routes.push(route);
        fingers.push(finger);
        passwords.push(password);
        pages.push(page);
    }
    if (empty) return pages;
    stage="enroll and settle";
    await rpc({op:"admit",routes});
    const open=async (index,expected=assets.candidate)=>{
        const p=pages[index];
        const loaded=await p.goto(origin+"/#receive");
        assert.equal(loaded.headers()["cache-control"],"no-store");
        assert.equal(loaded.headers()["content-security-policy"],expected.csp);
        await click(p,"select-owner");
        await p.fill("#passphrase",passwords[index]);
        await click(p,"open");
        await p.waitForSelector("#load-payments");
    };
    return {pages,open,fingers,routes,passwords};
}

async function checkHistory(page,expected) {
    const activity=page.locator("#activity-list li");
    if (expected>10) {
        await page.evaluate(()=>{location.hash="activity";});
        for (let shown=10;shown<expected;shown+=10) {
            await click(page,"show-earlier-activity");
            await until(async()=>await activity.count()===Math.min(shown+10,expected));
        }
    }
    assert.equal(await activity.count(),expected);
}

async function automaticInbox({pages,open}) {
    const [first,second]=pages;
    stage="automatic fixed collection";
    await open(0);
    await until(async()=>await text(first,"balance")===String(automaticSats),receipts>1?500000:18000);
    assert.equal(count(0,"session",200),1);
    assert.equal(count(0,"export",200),receipts);
    assert.equal(count(0,"export",429),deferrals?1:0);
    assert.equal(count(0,"export",409),deferrals);
    await rpc({op:"check",count:receipts});
    stage="follow-up poll";
    await until(async()=>count(0,"poll",200)>=(deferrals?4:2));
    await checkHistory(first,receipts);
    assert.equal(count(0,"export",200),receipts);
    console.log("PASS fixed owner signed automatic credits",receipts,"pending deferrals",deferrals,"no duplicate");
    stage=both?"signed guest session":"guest is manual";
    await open(1);
    await until(async()=>await text(second,"balance")==="0");
    if (both) {
        await until(async()=>count(1,"poll",200)>0,50000);
        assert.equal(count(1,"session",200),1);
        assert.equal(count(1,"export",200),0);
    } else {
        assert.equal(count(1,"session",401),1);
        assert(!trace.some(([i,m])=>i===1&&["poll","export"].includes(m)));
    }
    await rpc({op:"check",count:receipts});
}

async function directTrial({pages,fingers,passwords},stale) {
    const [first,second]=pages;
    stage="private read-only MCP";
    const tls={cert:readFileSync("server.crt"),key:readFileSync("server.key")};
    const {privateKey,publicKey}=await generateKeyPair("ES256");
    const settings={resource:"https://"+host+"/mcp",subject:crypto.randomUUID(),clientId:"fixture-app",
        walletOrigin:origin,walletBinding:await text(second,"agent-binding"),
        jwks:{keys:[{...await exportJWK(publicKey),alg:"ES256",kid:"test",use:"sig"}]}};
    const issue=scope=>new SignJWT({iss:settings.issuer,aud:settings.resource,sub:settings.subject,
        client_id:settings.clientId,scope}).setIssuedAt().setExpirationTime("10m")
        .setProtectedHeader({alg:"ES256",typ:"at+jwt",kid:"test"}).sign(privateKey);
    const localFetch=(input,init)=>{
        const url=new URL(input instanceof Request?input.url:input);
        if (url.host===host) return gateway.forward(input,init);
        assert(url.protocol==="https:" && url.hostname==="127.0.0.1");
        return fetch(input,init);
    };
    oauth=await authorizationFixture(tls,localFetch,settings.resource,settings.clientId,issue);
    settings.issuer=oauth.issuer;
    await second.evaluate(()=>{location.hash="settings";});
    async function pair(allowReturn) {
        const link=await gateway.start(settings,allowReturn);
        await second.setInputFiles("#agent-file",{name:"link.json",mimeType:"application/json",
            buffer:Buffer.from(JSON.stringify(link))});
        await click(second,"agent-connect");
        await until(async()=>(await text(second,"agent-state")).includes("Read only"));
    }
    async function disconnect() {
        await click(second,"agent-disconnect");
        await until(async()=>await text(second,"agent-state")==="Disconnected");
        assert((await reader.callTool({name:"wallet_info",arguments:{}})).isError);
    }
    await pair(false);
    reader=await oauth.connect("wallet:read");
    const read=async(name,args={})=>{
        const r=await reader.callTool({name,arguments:args});
        assert(!r.isError);
        return r.structuredContent;
    };
    assert.equal((await reader.listTools()).tools.length,5);
    assert.equal((await read("wallet_balance")).spendable_sat,0);
    if (stale) stale.push(await download(first));

    stage="Direct re-spend before manual collection";
    const reference=async()=>{
        const refs=await Promise.all(pages.map(page=>page.locator("#activity-list code").first().textContent()));
        assert(/^[0-9a-f]{32}$/.test(refs[0]) && refs[0]===refs[1]);
        return refs[0];
    };
    await first.evaluate(()=>{location.hash="send";});
    await first.fill("#address","second@lightning-goats.com");
    await first.fill("#address-amount","1");
    await click(first,"review-address");
    await first.waitForSelector("#confirm-direct");
    assert.equal(await text(first,"direct-address"),"second@lightning-goats.com");
    for (const [key,value] of [["direct-total","1"],["direct-net","1"],["direct-fee","0"]]) {
        assert.equal(await text(first,key),value);
    }
    await click(first,"confirm-direct");
    await until(async()=>await text(first,"balance")===String(automaticSats-1)&&await text(second,"balance")==="1");
    await rpc({op:"check",count:receipts+2});
    const outbound=await reference();
    assert.equal(gifts.size,1);
    const history=(await read("wallet_history")).entries;
    assert.equal(history.length,1);
    const credited=await read("wallet_receipt",{operation_id:history[0].operation_id});
    assert.deepEqual([credited.receipt_reference,credited.status,credited.fee_sat],[outbound,"credited",0]);
    assert.equal((await read("wallet_balance")).spendable_sat,1);

    stage="independent SDK receipt";
    const input={url:"https://"+gateway.authority+"/mcp",resource:settings.resource,issuer:settings.issuer,
        client:settings.clientId,ca:process.cwd()+"/server.crt",reference:outbound,count:1};
    const verify=oauth.approveReader();
    const child=spawn(process.env.CAS_MCP_PYTHON,["-sB","wallet/agent/test-reader.py"],{
        stdio:["pipe","ignore","ignore"],timeout:25000,
        env:{PATH:process.env.PATH,PYTHONPATH:process.env.CAS_MCP_PYTHONPATH??""},
    });
    const done=once(child,"close");
    child.stdin.on("error",()=>{});
    child.stdin.end(JSON.stringify(input));
    assert.equal((await done)[0],0);
    verify();
    await disconnect();
    console.log("PASS ordinary Send, native address resolution and recheck, both private SDKs saw exact 1 sat credit before manual claim");

    stage="private return connection";
    await pair(true);
    if (interrupted) {
        assert(stale);
        writer=await oauth.connect("wallet:read wallet:prepare wallet:execute");
        assert.equal((await writer.listTools()).tools.length,7);
    } else {
        oauth.approvePythonReturn();
        writer=pythonClient(input);
        await writer.ready();
    }
    oauth.verify();
    await second.click("#agent-allowance summary");
    await second.fill("#agent-destination","first@lightning-goats.com");
    await second.fill("#agent-fingerprint",fingers[0]);
    await click(second,"agent-review");
    await click(second,"agent-grant");
    await until(async()=>(await text(second,"agent-state")).includes("1 sat allowed"));
    assert.equal((await read("wallet_info")).remaining_sat,0);
    if (stale) stale.push(await downloadWithGrant(second,passwords[1],mint));
    if (interrupted) {
        stage="lose committed return before delivery and revoke";
        delivery=new Delivery();
        const pending=await reserveReturn({writer,read,second,click,until,text,delivery});
        await disconnect();
        assert.equal(gifts.size,1);
        assert.deepEqual(lookups,[[0,"second"],[0,"second"],[1,"first"],[1,"first"],[1,"first"],[1,"first"]]);
        await rpc({op:"check",count:receipts+3});
        console.log("PASS committed private return, reply lost, grant consumed and revoked, no return published");
        return {references:[outbound],pending};
    }
    const operation=await writer.review();
    await until(async()=>await text(first,"balance")===String(automaticSats)&&await text(second,"balance")==="0");
    await writer.received();
    const paid=await read("payment_status",operation);
    assert.equal(paid.receipt_reference,await reference());
    assert.equal(paid.status,"redeemed");
    assert.notEqual(outbound,paid.receipt_reference);
    assert.equal(gifts.size,2);
    assert.deepEqual(lookups,[[0,"second"],[0,"second"],[1,"first"],[1,"first"],[1,"first"],[1,"first"]]);
    await click(second,"agent-revoke");
    await until(async()=>(await text(second,"agent-state")).includes("Read only"));
    await writer.revoked();
    await disconnect();
    await rpc({op:"check",count:receipts+4});
    console.log("PASS authorized fixture re-spend through MCP, first restored to",automaticSats,
        "guest to 0,",edge?"independent relay,":"duplicate relay delivery,","no second spend after revocation");
    return {references:[paid.receipt_reference,outbound]};
}

async function interruptClaim({pages}) {
    const [,second]=pages;
    await second.evaluate(()=>{location.hash="receive";});
    if (both) {
        stage="automatic guest claim after revocation";
        assert.equal(count(1,"export",200),0);
        dropClaim=true;
        await rpc({op:"fund-guest"});
    } else {
        stage="guest manual listing";
        await click(second,"load-payments");
        const claim=second.locator("#address-payments button");
        await claim.waitFor();
        assert.equal(await claim.count(),1);
        stage="guest manual claim";
        dropClaim=true;
        await claim.click();
    }
    // The zero-rate balance refresh finishes asynchronously after the
    // pending label. Require both observations on the same render.
    await until(async()=>!dropClaim&&(await text(second,"pending-balance")).includes("15 sats expected") &&
        await text(second,"balance")==="0",both?65000:18000);
    assert.equal(count(1,"export",200),1);
    if (both) assert(!trace.some(([i,m])=>i===1&&m==="inbox"));
    await rpc({op:"check",count:receipts+5});
    stage="close linked build with pending guest credit";
    for (const page of pages) {
        await page.evaluate(()=>{location.hash="settings";});
        await click(page,"lock");
        await page.waitForSelector("#open");
        await checkCache(page);
    }
    await reader.close();
    reader=undefined;
    oauth.close();
    oauth=undefined;
    await gateway.close();
    gateway=undefined;
}

async function rollback({pages,open},references) {
    const {candidate,fallback}=assets;
    const [first,second]=pages;
    stage="offline message";
    for (const page of pages) {
        await page.context().setOffline(true);
        await page.goto(origin+"/");
        assert.equal(await page.locator("h1").textContent(),"Wallet offline");
        assert.equal(await page.locator("button").count(),0);
        await page.context().setOffline(false);
        // Reconnect to the normal locked shell. The offline message
        // deliberately forbids scripts and workers.
        await page.reload();
        await page.waitForSelector("#select-owner");
        await checkCache(page);
    }
    stage="retire worker from online locked shell";
    assets.retire();
    for (const page of pages) await retireWorker(page);
    console.log("PASS only the offline message cached, no controls offline, worker unregistered and cache cleared");
    await rpc({op:"rollback"});
    stage="incompatible runtime and static pair";
    for (const [code,settings] of [[candidate,fallback],[fallback,candidate]]) {
        assets.activate(code,settings);
        await first.goto(origin+"/new");
        await first.goto(origin+"/#settings");
        await until(async()=>(await text(first,"status")).includes("configuration is unavailable"));
        assert(!await first.isVisible("#open"));
        assert.deepEqual(errors.splice(0),["page"]);
    }
    stage="fixed pilot and guest under restricted fallback";
    assets.activate(fallback);
    for (const [i,page] of pages.entries()) {
        await page.goto(origin+"/new");
        await open(i,fallback);
        // A pending automatic claim is recovered by the wallet on unlock,
        // even if its browser session has been disabled in the fallback.
        await until(async()=>await text(page,"balance")===String(i?(both?15:0):automaticSats));
        assert(await page.locator("#agent-panel").evaluate(node=>node.hidden));
        assert.deepEqual(await page.locator("#activity-list code").allTextContents(),references);
    }
    if (!both) {
        assert((await text(second,"pending-balance")).includes("15 sats expected"));
        stage="manual guest output restore";
        await click(second,"recover");
        await until(async()=>await text(second,"balance")==="15");
    }
    await until(async()=>count(0,"export",409)>deferrals);
    assert.equal(count(0,"export",200),receipts);
    assert.equal(count(0,"export",429),deferrals?1:0);
    assert.equal(count(0,"session",200),2);
    assert.equal(count(1,"session",401),both?1:2);
    assert.equal(count(1,"session",200),both?1:0);
    assert.equal(gifts.size,2);
    console.log("PASS rejected mixed asset pairs, reopened original vaults without link, recovered original pending credit under restricted web fallback");
    await rpc({op:"check",count:receipts+5});
    assert.equal(count(1,"export",200),1);
    assert(!trace.some(([i,m,s])=>s>=400 &&
        !(i===1 && m==="session" && s===401) && !(i===0 && m==="export" && [409,429].includes(s))));
    assert.deepEqual(errors,[]);
    for (const [i,page] of pages.entries()) {
        await checkHistory(page,i?3:receipts+2);
        assert.equal(await page.locator("#activity-list code").count(),2);
        assert(!await page.isVisible("#pending-balance"));
    }
    console.log(both?"PASS both automatic inboxes, one interrupted guest claim after revocation, manual-only rollback, fixed zap unspent":
        "PASS guest automatic session refused, signed manual guest credit once, fixed zap left unspent");
}

async function run() {
    assert(/^https:\/\/127\.0\.0\.1:[0-9]+$/.test(url));
    const {owners,signer,phase,backup}=await rpc({op:"start"});
    assert(["pilot","capture","replay"].includes(phase));
    if (process.env.CAS_TEST_NAK) {
        assert(process.env.CAS_TEST_PACKAGED_ASSETS==="yes");
        stage="start independent loopback relay";
        edge=await relayEdge();
        observer=observeRelay({subscriptions,gifts,delivery:()=>delivery,origin:relay});
    }
    if (phase==="replay") {
        assets=await walletOrigin({owners,signer,host,relay,variant:"restored-"});
        assert.equal(Boolean(backup.pending),interrupted);
        if (interrupted) delivery=new Delivery();
        await restorePairs({owners,mint,origin,backup,rpc,until,click,text,count,trace,errors,gifts,lookups,
            delivery,fresh:()=>profiles(owners,true),stageAt:label=>{stage=label;}});
        return;
    }
    gateway=await stagedGateway(process.cwd(),process.env.CAS_MCP_BUNDLE);
    assets=await walletOrigin({owners,signer,host,relay});
    const wallets=await profiles(owners);
    await automaticInbox(wallets);
    const stale=phase==="capture"?[]:undefined;
    const {references,pending}=await directTrial(wallets,stale);
    if (receipts===8) {
        assert.equal(phase,"pilot");
        await writer.close();
        writer=undefined;
        await reader.close();
        reader=undefined;
        oauth.close();
        oauth=undefined;
        await gateway.close();
        gateway=undefined;
        delivery=new Delivery();
        await sendBothWays({delivery,wallets,references,rpc,until,click,text,gifts,subscriptions,
            trace,lookups,errors,stageAt:label=>{stage=label;}});
        return;
    }
    if (stale) {
        stage="capture encrypted backups before source exit";
        assert.deepEqual(errors,[]);
        await freezePair({wallets,stale,references,pending,rpc,click,text,until});
        return;
    }
    await interruptClaim(wallets);
    await rollback(wallets,references);
}

try {
    await run();
    if (edge) {
        stage="verify browser publications, responses and subscriptions";
        edge.verify();
        if (interrupted) observer.check(1,delivery.publications.length ? 2 : 1);
        else if (receipts===8) observer.check(10,18);
        else observer.check(2,2);
    }
}
catch(error) {
    failure(stage,error);
    console.error("Classifications only",JSON.stringify(trace.slice(-12)),errors.length);
} finally {
    if (browser) await browser.close();
    await edge?.close();
    assets?.close();
    await writer?.close();
    await reader?.close();
    oauth?.close();
    await gateway?.close();
    await close().catch(error=>failure("issuer close",error));
}
