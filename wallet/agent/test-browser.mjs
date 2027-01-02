// Chromium exercises the ordinary wallet UI, the packaged web process and
// a separate SDK client. All origin names below are intercepted in process.
import {strict as assert} from "node:assert";
import {once} from "node:events";
import {existsSync,readFileSync} from "node:fs";
import {spawn,execFileSync} from "node:child_process";
import {request} from "node:http";
import {createServer} from "node:https";
import {createHash, X509Certificate} from "node:crypto";
import {setTimeout as pause} from "node:timers/promises";
import {chromium} from "playwright";
import {build} from "esbuild";
import {getPublicKey, generateSecretKey, finalizeEvent, verifyEvent} from "nostr-tools/pure";
import {generateKeyPair,exportJWK,SignJWT} from "jose";
import {authorizationFixture} from "./test-oauth.mjs";
import {pathToFileURL} from "node:url";
import {pythonClient,stagedGateway} from "./test-gateway.mjs";
import {inheritedMint,restoreRoutes} from "./test-recovery.mjs";
import {fixture,failure} from "../tests/offline/fixture.mjs";

const [root,binary,python] = process.argv.slice(2);
const walletOrigin = "https://wallet.lightning-goats.com";
const cas = "https://lightning-goats.com";
const bundle = process.env.CAS_MCP_BUNDLE;
const deliveryTest = process.env.CAS_TEST_DELIVERY === "yes";
const coupled = process.env.CAS_TEST_COUPLED_FD;
const pythonReturn = process.env.CAS_TEST_MCP_EDGE==="python";
const edgeTest = pythonReturn || process.env.CAS_TEST_MCP_EDGE==="yes";
const principal = process.env.CAS_TEST_PRINCIPAL === "yes";
if (principal) assert(edgeTest);
if (edgeTest) assert(bundle && !coupled && !deliveryTest && process.env.CAS_MCP_PYTHON);
let gateway,writer;
if (coupled) assert(bundle && !deliveryTest && /^[1-9][0-9]*$/.test(coupled) && Number(coupled)>2);
let dropAfterCommit = -1;
const pkg = bundle ? pathToFileURL(bundle+"/wallet/agent/") : new URL("./",import.meta.url);
const {privateServer} = await import(new URL("mcp.mjs",pkg));
const {privateBridge} = await import(new URL("bridge.mjs",pkg));
const mint = bundle ? "https://mint.lightning-goats.com" : "https://mint.example.com";
const relay = "wss://relay.example.com";
const credentials = root+"/creds";
let socketPath = root+"/edge.sock";
const owners = [generateSecretKey(),generateSecretKey()];
const passwords = owners.map(()=>crypto.randomUUID());
const ids = owners.map(key=>getPublicKey(key));
const names = ["first","second"];
const addresses = names.map(n=>n+"@lightning-goats.com");
const {rpc,close} = coupled ? inheritedMint(Number(coupled)) : fixture(python,principal ? "principal" : "direct");
let stage = "setup", binaryProcess,browser,server,client,oauth;
const forbidden = [], errors = [], gifts = new Map(), subscriptions = new Map();
const publications = [];

async function backup(page) {
    await view(page,"settings");
    const [file] = await Promise.all([page.waitForEvent("download"),click(page,"download")]);
    const buffer = readFileSync(await file.path());
    await file.delete();
    return {name:"wallet.caswallet",mimeType:"application/json",buffer};
}

const invited = String(Math.floor(Date.now()/1000)-2);

async function startCAS() {
    binaryProcess = spawn(binary,["serve"],{stdio:"ignore",env:{
        CAS_DB_SOCKET:root,CAS_DB_NAME:"cashu_address",CAS_DB_USER:"cas_web",CAS_EDGE_ENDPOINT:socketPath,
        CAS_ORIGIN:cas,CAS_MINT_URL:mint,CAS_APPROVED_RELAYS:relay,CAS_ROUTE_KEY_ID:"test",
        CREDENTIALS_DIRECTORY:credentials,CAS_FIXED_FREE_OWNER:ids[0],CAS_FIXED_FREE_ALIAS:names[0],
        CAS_GUEST_FREE_OWNER:ids[1],CAS_GUEST_FREE_ALIAS:names[1],CAS_GUEST_SINCE_UNIX:invited,
        CAS_ENROLLMENT_ENABLED:"yes",CAS_DIRECT_CASHU_ENABLED:"yes",CAS_WALLET_API_ORIGIN:walletOrigin,
    }});
    await until(()=>existsSync(socketPath));
}

async function stopCAS() {
    if (binaryProcess?.exitCode===null) {
        const done = once(binaryProcess,"exit");
        binaryProcess.kill("SIGTERM");
        await done;
    }
}

async function coupledRestore({profiles,profile,staleFirst,staleSecond,call,bridge,file,prepared,reference,before}) {
    stage = "coupled backup with one reserved return";
    const latest = [];
    for (const p of profiles) latest.push(await backup(p));
    assert.equal(gifts.size,1);
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:3});
    for (const p of profiles) {
        await click(p,"lock");
        await p.waitForSelector("#open");
        await p.context().close();
    }
    await call("wallet_info",{},true);
    stage = "restore browser CAS routes from verified WAL";
    await stopCAS();
    restoreRoutes(root);
    socketPath = root+"/recovered.sock";
    await startCAS();
    await rpc({op:"reopen"});
    async function restore(i,checkpoint) {
        const page = await profile(i);
        await page.goto(walletOrigin+"/#settings");
        await click(page,"select-owner");
        await page.fill("#passphrase",passwords[i]);
        await page.setInputFiles("#backup-file",checkpoint);
        await click(page,"restore-button");
        await page.waitForSelector("#restore-proof-check");
        await view(page,"settings");
        await page.waitForSelector("#agent-connect");
        assert.equal(await text(page,"agent-state"),"Disconnected");
        assert(!await page.isVisible("#agent-revoke") && !await page.isVisible("#agent-disconnect"));
        return page;
    }
    async function check(page,removed,balance="0") {
        await click(page,"check-restored-proofs");
        await until(async()=>!await page.isVisible("#restore-proof-check") && await text(page,"balance")===balance);
        assert((await text(page,"status")).includes("Removed "+removed+" spent"));
    }
    stage = "stale snapshots after issuer recovery";
    for (const [i,checkpoint] of [staleFirst,staleSecond].entries()) {
        const page = await restore(i,checkpoint);
        await check(page,1);
        await page.context().close();
    }
    await call("execute_payment",prepared,true);
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:3});
    console.log("PASS stale copies excluded both spent inputs, no live link or restored allowance");

    stage = "two fresh profiles and original pending inputs";
    const first = await restore(0,latest[0]);
    const second = await restore(1,latest[1]);
    await check(first,0);
    assert((await text(second,"pending-balance")).includes("1 sats reserved"));
    await view(second,"send");
    await click(second,"send-check");
    await until(async()=>!await second.isVisible("#send-pending") && await second.isEnabled("#check-restored-proofs"));
    await check(second,0);
    for (const [i,p] of [first,second].entries()) {
        await view(p,"receive");
        await click(p,"load-address");
        await until(async()=>await text(p,"address-status")===addresses[i]);
        assert(!await p.isVisible("#save-address"));
    }
    assert.equal(gifts.size,1);
    console.log("PASS restored WAL copy preserves both addresses, encrypted routes and consents with authenticated reads");
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:3,restores:1});
    stage = "manual release of restored return";
    await view(second,"send");
    await click(second,"retry-direct");
    await until(async()=>await text(first,"balance")==="1" && gifts.size===2);
    await click(second,"retry-direct");
    await until(async()=>await second.isEnabled("#retry-direct"));
    assert.equal(publications.length,3);
    assert.equal(publications[1],publications[2]);
    assert.equal(gifts.size,2);

    stage = "fresh link can only read the existing status";
    await view(second,"settings");
    await second.setInputFiles("#agent-file",{...file,buffer:Buffer.from(JSON.stringify(bridge.createPairing()))});
    await click(second,"agent-connect");
    await until(async()=> (await text(second,"agent-state")).includes("Read only"));
    assert.equal((await call("wallet_info")).remaining_sat,0);
    await call("execute_payment",prepared,true);
    const result = await call("payment_status",prepared);
    assert.equal(result.status,"redeemed");
    assert.notEqual(result.receipt_reference,reference);
    assert.equal((await call("wallet_balance")).reserved_sat,0);
    await click(second,"agent-disconnect");
    await until(async()=>await text(second,"agent-state")==="Disconnected");
    await call("wallet_info",{},true);

    stage = "coupled final issuer and wallet reopen";
    const final = [];
    for (const p of [first,second]) {
        final.push(await backup(p));
        await click(p,"lock");
        await p.waitForSelector("#open");
        await p.context().close();
    }
    await rpc({op:"reopen"});
    for (const [i,checkpoint] of final.entries()) {
        const page = await restore(i,checkpoint);
        await check(page,0,String(1-i));
        assert(!await page.isVisible("#pending-balance"));
        assert.deepEqual(await page.locator("#activity-list code").allTextContents(),[result.receipt_reference,reference]);
        const rows = await page.locator("#activity-list li").allTextContents();
        assert.equal(rows.length,2);
        assert(rows.every(r=>r.includes("Direct Cashu") && r.includes("0 sats fee")));
        assert.equal(rows.filter(r=>r.startsWith("Sent ")).length,1);
        assert.equal(rows.filter(r=>r.startsWith("Received ")).length,1);
    }
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:4,restores:1});
    assert.equal(forbidden.length,0);
    assert(errors.every(([kind,n])=>kind==="second" && n===404));
    console.log("PASS coupled interrupted return, fresh encrypted wallet restores, one exact restore and byte-identical manual replay");
    console.log("PASS 1/0 to 0/1 to 1/0, each history reconciled, no grant, zero fees and no extra dispatch");
}

function localRequest(url,operation,body) {
    const headers = {host:url.host,origin:walletOrigin};
    for (const name of ["content-type","authorization","access-control-request-method","access-control-request-headers"]) {
        if (operation.headers()[name]) headers[name] = operation.headers()[name];
    }
    if (body) headers["content-length"]=body.length;
    return new Promise((resolve,reject)=>{
        const http = request({socketPath,path:url.pathname+url.search,method:operation.method(),headers},res=>{
            const chunks=[];
            res.on("data",chunk=>chunks.push(chunk));
            res.on("end",()=>{
                const reply = {};
                for (const [key,value] of Object.entries(res.headers)) {
                    if (/^access-control-|^content-type$|^cache-control$/.test(key)) reply[key]=value;
                }
                if (res.statusCode >= 400) errors.push([url.pathname.split("/").at(-1),res.statusCode]);
                resolve({status:res.statusCode,headers:reply,body:Buffer.concat(chunks)});
            });
        });
        http.on("error",reject);
        http.end(body);
    });
}

function relaySocket(ws) {
    const send = frame => ws.send(JSON.stringify(frame));
    const deliver = (sub,event) => {
        if (event.tags.some(([tag,p])=>tag==="p"&&sub.allowed.includes(p))) {
            sub.send(["EVENT",sub.id,event]);
            sub.send(["EVENT",sub.id,event]);
        }
    };
    ws.onClose(()=>subscriptions.delete(ws));
    ws.onMessage(message=>{
        const [type,id,filter] = JSON.parse(message);
        if (type === "REQ") {
            assert.deepEqual(filter.kinds,[1059]);
            const sub = {id,allowed:filter["#p"],send};
            subscriptions.set(ws,sub);
            for (const event of gifts.values()) deliver(sub,event);
            send(["EOSE",id]);
        } else if (type === "EVENT") {
            assert(id.kind === 1059 && verifyEvent(id));
            publications.push(createHash("sha256").update(message).digest("hex"));
            gifts.set(id.id,id);
            for (const sub of subscriptions.values()) deliver(sub,id);
            send(["OK",id.id,true,""]);
        } else if (type === "CLOSE") subscriptions.delete(ws);
        else throw new Error("Unexpected relay method");
    });
}

const until = async condition => {
    for (let n=0;n<120;n++) {
        if (await condition()) return;
        await pause(75);
    }
    throw new Error("expected transition missing");
};
const text = (page,selector) => page.locator("#"+selector).textContent();
const click = (page,id) => page.locator("#"+id).click();
const view = (page,name) => page.evaluate(hash=>{location.hash=hash;},name);

// A separate ordinary Send run. No MCP spend authority or additional scopes.
// Withhold each response only after the real fixture ledger committed the swap.
async function deliveryTrial(pages,before) {
    const balances = [122,0], references = [];
    const lock = async page => {
        await view(page,"settings");
        await click(page,"lock");
        await page.waitForSelector("#open");
        await page.reload();
    };
    const unlock = async i => {
        const page = pages[i];
        await click(page,"select-owner");
        await page.fill("#passphrase",passwords[i]);
        await click(page,"open");
        await page.waitForSelector("#wallet");
    };
    assert.equal(before.backing,122);
    for (const sats of [1,21,100]) {
        for (const i of [0,1]) {
            const j = 1-i, sender = pages[i], recipient = pages[j];
            const count = references.length;
            stage = "recipient offline "+sats;
            await lock(recipient);
            await until(()=>subscriptions.size===1);
            await view(sender,"send");
            await sender.fill("#address",addresses[j]);
            await sender.fill("#address-amount",String(sats));
            await click(sender,"review-address");
            await sender.waitForSelector("#confirm-direct");
            assert.equal(await text(sender,"direct-address"),addresses[j]);
            for (const [key,value] of [["direct-fee",0],["direct-total",sats],["direct-net",sats]]) {
                assert.equal(await text(sender,key),String(value));
            }
            stage = "sender reply unavailable "+sats;
            dropAfterCommit = i;
            await click(sender,"confirm-direct");
            await sender.waitForSelector("#send-check");
            assert.equal(dropAfterCommit,-1);
            assert((await text(sender,"pending-balance")).includes("reserved"));
            assert(!await sender.isVisible("#review-address"));
            assert.equal(gifts.size,count);
            await lock(sender);
            await rpc({op:"reopen"});
            await unlock(i);
            await view(sender,"send");
            await click(sender,"send-check");
            balances[i] -= sats;
            await until(async()=>gifts.size===count+1 && await text(sender,"balance")===String(balances[i]));
            const reference = await sender.locator("#activity-list code").first().textContent();
            assert.match(reference,/^[a-f0-9]{32}$/);
            assert(!references.includes(reference));
            references.unshift(reference);
            // Acknowledgment and repeat delivery cannot change the offline balance.
            stage = "offline delivery replay "+sats;
            await click(sender,"retry-direct");
            await until(async()=>await sender.isEnabled("#retry-direct"));
            assert.equal(gifts.size,count+1);
            assert.equal(publications.length,2*(count+1));
            assert.equal(publications.at(-1),publications.at(-2));
            assert.equal(new Set(publications).size,count+1);
            const offline = count*2+1;
            assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:offline,restores:offline});
            stage = "recipient reply unavailable "+sats;
            dropAfterCommit = j;
            await unlock(j);
            await until(async()=>dropAfterCommit===-1 && (await text(recipient,"pending-balance")).includes("expected"));
            await lock(recipient);
            await rpc({op:"reopen"});
            await unlock(j);
            balances[j] += sats;
            await until(async()=>await text(recipient,"balance")===String(balances[j]));
            stage = "reconcile both histories "+sats;
            for (const page of pages) {
                assert(!await page.isVisible("#pending-balance"));
                assert.deepEqual(await page.locator("#activity-list code").allTextContents(),references);
                const row = await page.locator("#activity-list li").first().textContent();
                assert(row.includes("Direct Cashu") && row.includes("0 sats fee"));
                assert(row.startsWith((page===sender?"Sent ":"Received ")+sats+" sats"));
            }
            assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:offline+1,restores:offline+1});
        }
        assert.deepEqual(balances,[122,0]);
        console.log("PASS ordinary Send both ways at",sats,sats===1 ? "sat" : "sats",
            "with offline recipient, identical retry, restart and original output recovery on each side");
    }
    assert.equal(gifts.size,6);
    assert.equal(forbidden.length,0);
    assert(errors.every(([kind,n])=>kind==="second" && n===404));
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:12,restores:12});
    console.log("PASS 122 backed, 6 unique gifts, 12 swaps, 12 original restores, no pending balance, fees or external dispatch");
}

async function run() {
    const cert = readFileSync(root+"/server.crt");
    const tls = {cert,key:readFileSync(root+"/server.key")};
    if (edgeTest) {
        gateway = await stagedGateway(root,bundle);
    } else {
        server = createServer(tls);
        server.listen(0,"127.0.0.1");
        await once(server,"listening");
    }
    const authority = gateway?.authority ?? "127.0.0.1:"+server.address().port;
    const host = bundle ? "wallet-agent.example.invalid" : authority;
    // Isolated TLS proxy fixture. Only the SDK connects at our loopback
    // listener name. Chromium uses the bundle's actual WSS name and Host.
    if (bundle && !gateway) server.on("request",req=>{
        if (req.headers.host === authority) req.headers.host = host;
    });
    const {privateKey,publicKey} = await generateKeyPair("ES256");
    const settings = {resource:"https://"+host+"/mcp",
        subject:crypto.randomUUID(),clientId:"fixture-app",walletOrigin,allowReturn:true,
        jwks:{keys:[{...await exportJWK(publicKey),alg:"ES256",kid:"test",use:"sig"}]}};
    await startCAS();
    stage = "wallet build and disposable browser";
    if (!bundle) execFileSync(process.execPath,["build.mjs"],{cwd:"wallet",stdio:"pipe",env:{
        PATH:process.env.PATH,WALLET_FIXTURE:"yes",WALLET_FIXTURE_CANONICAL:"yes",
        WALLET_MULTIPLE_ACCOUNTS:"yes",WALLET_CAS_RECEIVE:"yes",WALLET_OWNER_PUBKEY:ids[0],
        WALLET_INTERNAL_ONLY:"yes",WALLET_DIRECT_CASHU:"yes",WALLET_RECEIVE_RELAY:relay,
        WALLET_DELIVERY_RELAY:relay,WALLET_DELIVERY_SIGNER_PUBKEY:getPublicKey(generateSecretKey()),
        WALLET_AGENT_BRIDGE:"wss://"+authority+"/wallet-link",
    }});
    const funding = [];
    for (const sats of deliveryTest ? [1,21,100] : principal ? [21] : [1]) {
        funding.push(...await rpc({op:"fund",sats}));
    }
    const initial = deliveryTest ? 122 : principal ? 0 : 1;
    let before = await rpc({op:"snapshot"});
    // Only the fixture funds a new, real encrypted vault. The wallet build has
    // no test entry point, balance override or access to fixture controls.
    const bootstrap = (await build({stdin:{contents:
        "import {createVault} from './vault.js';import {newWallet} from './wallet.js';"+
        "window.fixtureFund=async(context,password,proofs)=>{await createVault(context,password,{...newWallet(),proofs})};",
        resolveDir:process.cwd()+"/wallet/src"},bundle:true,write:false})).outputFiles[0].text;
    const spki = new X509Certificate(cert).publicKey.export({type:"spki",format:"der"});
    browser = await chromium.launch({headless:true,executablePath:process.env.CAS_CHROMIUM,
        args:["--disable-background-networking","--host-resolver-rules="+
            (bundle?"MAP "+host+" "+authority+", ":"")+"MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            "--ignore-certificate-errors-spki-list="+createHash("sha256").update(spki).digest("base64")]});
    const dist = bundle ? bundle+"/wallet/dist/" : "wallet/dist-fixture/";
    const runtime = {owner:ids[0],relay,multipleAccounts:true,directCashu:true,internalOnly:true,privateAgent:true,
        automaticInbox:false,deliverySigner:getPublicKey(generateSecretKey())};
    let feePreview = false, runtimeMatch = true;
    const csp = readFileSync(dist+"CONTENT-SECURITY-POLICY.txt","utf8").trim();
    const profiles = [];
    const fingers = [];
    async function profile(index) {
        stage = "profile "+index;
        const context = await browser.newContext({serviceWorkers:"block",
            viewport:index ? {width:390,height:845} : {width:1280,height:890}});
        await context.routeWebSocket(relay+"/**",relaySocket);
        await context.route("**/*",async route=>{
            const op = route.request(), url = new URL(op.url());
            try {
                if (url.origin === walletOrigin) {
                    const path = url.pathname.slice(1) || "index.html";
                    if (path === "wallet-config.json" && bundle) return route.fulfill({
                        json:runtimeMatch ? runtime : {...runtime,internalOnly:false}});
                    if (path === "seed-fixture") return route.fulfill({contentType:"text/html",body:"<!doctype html>"});
                    if (!/^[a-z0-9.-]+$/.test(path) || !existsSync(dist+path)) return route.fulfill({status:404});
                    return route.fulfill({path:dist+path,headers:{"content-security-policy":csp,"cache-control":"no-store"}});
                }
                if (url.origin === cas && /^\/api\/v1\/(account\/|direct-cashu\/)/.test(url.pathname)) {
                    const reply = await localRequest(url,op,op.postDataBuffer());
                    return route.fulfill(reply);
                }
                if (url.origin === mint && /^\/v1\/(info|keys|keysets|keys\/[a-f0-9]+|swap|restore|checkstate)$/.test(url.pathname)) {
                    const headers = {"access-control-allow-origin":walletOrigin,"access-control-allow-methods":"GET, POST",
                        "access-control-allow-headers":"content-type"};
                    if (op.method()==="OPTIONS") return route.fulfill({status:204,headers});
                    const result = await rpc({op:"http",method:op.method(),path:url.pathname,body:op.postDataJSON()});
                    if (dropAfterCommit === index && url.pathname === "/v1/swap") {
                        dropAfterCommit = -1;
                        return route.fulfill({status:502,json:{},headers});
                    }
                    if (feePreview && url.pathname === "/v1/keysets") {
                        for (const key of result.keysets) key.input_fee_ppk = 100;
                    }
                    return route.fulfill({json:result,headers});
                }
                forbidden.push("unexpected request");
            } catch { forbidden.push("request failure"); }
            return route.abort();
        });
        await context.grantPermissions(["local-network-access"],{origin:walletOrigin});
        const page = await context.newPage();
        page.on("console",msg=>{
            const code = /net::(ERR_[A-Z_]+)/.exec(msg.text())?.[1];
            if (code) errors.push(["transport",code]);
        });
        page.setDefaultTimeout(9000);
        page.on("pageerror",err=>errors.push(["page",err.name]));
        await page.exposeFunction("signSynthetic", event=>{
            assert.equal(event.kind,27235);
            return finalizeEvent(event,owners[index]);
        });
        await page.addInitScript(owner=>{
            window.nostr={getPublicKey:async()=>owner, signEvent:event=>window.signSynthetic(event)};
        },ids[index]);
        return page;
    }
    for (const index of [0,1]) {
        const page = await profile(index);
        if (index === 0) {
            await page.goto(walletOrigin+"/seed-fixture");
            await page.addScriptTag({content:bootstrap});
            await page.evaluate(({config,pw,proofs})=>window.fixtureFund(config,pw,proofs),
                {config:{owner:ids[0],mint,multipleAccounts:true},pw:passwords[0],proofs:funding});
        }
        if (index === 0 && bundle) {
            stage = "refuse mismatched runtime";
            runtimeMatch = false;
            await page.goto(walletOrigin+"/#receive");
            await until(async()=> (await text(page,"status")).includes("configuration is unavailable"));
            assert.equal(await page.isVisible("#open"),false);
            assert.deepEqual(errors.splice(0),[["page","Error"]]);
            runtimeMatch = true;
            await page.goto(walletOrigin+"/seed-fixture");
        }
        stage = "open "+index;
        feePreview = index === 0 && !principal;
        await page.goto(walletOrigin+"/#receive");
        await click(page,"select-owner");
        await page.fill("#passphrase",passwords[index]);
        await click(page,"open");
        if (feePreview) {
            await until(async()=>await text(page,"balance")==="0" && (await text(page,"internal-balance")).includes(initial+" other"));
            feePreview=false;
            await view(page,"settings");
            await click(page,"lock");
            await page.waitForSelector("#open");
            await page.fill("#passphrase",passwords[index]);
            await click(page,"open");
            await view(page,"receive");
        }
        await until(async()=>await text(page,"balance")===String(index ? 0 : initial) && await page.isVisible("#load-address"));
        stage = "address review "+index;
        await click(page,"load-address");
        await page.waitForSelector("#save-address");
        assert((await text(page,"address-status")).includes(addresses[index]));
        fingers.push(await text(page,"wallet-fingerprint"));
        stage = "bind "+index;
        await click(page,"save-address");
        await until(async()=>await text(page,"address-status")===addresses[index]);
        await page.click("#direct-consent summary");
        await click(page,"enable-direct");
        await until(async()=>(await text(page,"direct-consent-state")).includes("are allowed"));
        profiles.push(page);
    }
    assert.notEqual(fingers[0],fingers[1]);
    if (bundle) console.log("PASS fixed runtime bundle and private bridge, rejected incompatible configuration");
    console.log("PASS positive-rate value held separately, desktop and mobile-sized Chromium, two independent profiles, review and signed enrollment, two explicit opt-ins on packaged CAS");

    const [first,second] = profiles;
    if (deliveryTest) return deliveryTrial(profiles,before);
    const context = {first,second,mint,relay,view,click,until,text,rpc,recipient:addresses[1]};
    if (principal) {
        stage = "fresh principal beside real positive-rate proofs";
        const {addPrincipal} = await import("./test-principal.mjs");
        before = await addPrincipal(context);
        assert.equal(gifts.size,0);
    }
    stage = "read-only pairing";
    settings.walletBinding = await text(second,"agent-binding");
    assert.notEqual(settings.walletBinding,await text(first,"agent-binding"));
    const issue = scope=>new SignJWT({iss:settings.issuer,aud:settings.resource,sub:settings.subject,
        client_id:settings.clientId,scope}).setIssuedAt().setExpirationTime("10m")
        .setProtectedHeader({alg:"ES256",typ:"at+jwt",kid:"test"}).sign(privateKey);
    const localFetch = (input,init) => {
        const url = new URL(input instanceof Request ? input.url : input);
        // Preserve the exact packaged resource indicator even when the TLS
        // fixture routes the SDK's request to a disposable loopback port.
        if (gateway && url.host===host) return gateway.forward(input,init);
        if (url.host===host) url.host=authority;
        assert(url.protocol==="https:" && url.hostname==="127.0.0.1");
        return fetch(input instanceof Request ? new Request(url,input) : url,init);
    };
    oauth = await authorizationFixture(tls,localFetch,settings.resource,settings.clientId,issue);
    settings.issuer = oauth.issuer;
    const bridge = gateway ? null : privateBridge(settings);
    if (bridge) bridge.attach(privateServer(settings,bridge.call,server));
    const pairing = gateway ? await gateway.start(settings,false) : bridge.createPairing();
    client = await oauth.connect("wallet:read");
    assert.equal((await client.listTools()).tools.length,5);
    const call = async (name,args={},fail=false) => {
        const r = await client.callTool({name,arguments:args});
        if (fail) {
            assert(r.isError);
            if (typeof fail==="string") assert.equal(r.content[0].text,fail);
            return;
        }
        assert(!r.isError);
        return r.structuredContent;
    };
    const file = {name:"pairing.json",mimeType:"application/json",
        buffer:Buffer.from(JSON.stringify(pairing))};
    await view(first,"settings");
    await first.setInputFiles("#agent-file",file);
    await click(first,"agent-connect");
    await until(async()=> (await text(first,"status")).includes("another wallet"));
    await call("wallet_info",{},true);
    console.log("PASS refused the same pairing file in the wrong browser profile");
    await view(second,"settings");
    await second.setInputFiles("#agent-file",file);
    await click(second,"agent-connect");
    await until(async()=> (await text(second,"agent-state")).includes("Read only"));
    assert.equal((await call("wallet_balance")).spendable_sat,0);
    const request = {request_id:crypto.randomUUID(),address:addresses[0],amount_sat:1};
    await call("prepare_payment",request,true);
    stage = "ordinary address review";
    await view(first,"send");
    await first.fill("#address",addresses[1]);
    await first.fill("#address-amount","1");
    await click(first,"review-address");
    await first.waitForSelector("#confirm-direct");
    assert.equal(await text(first,"direct-address"),addresses[1]);
    for (const [key,expected] of [["direct-total","1"],["direct-net","1"],["direct-fee","0"]]) {
        assert.equal(await text(first,key),expected);
    }
    stage = "consent revoked at commitment";
    await view(second,"receive");
    await click(second,"disable-direct");
    await until(async()=>(await text(second,"direct-consent-state")).includes("disabled"));
    await click(first,"confirm-direct");
    await until(async()=>!await first.isVisible("#confirm-direct") && await first.isEnabled("#review-address"));
    assert.deepEqual(before,await rpc({op:"snapshot"}));
    assert.equal(gifts.size,0);
    await click(second,"enable-direct");
    await until(async()=>(await text(second,"direct-consent-state")).includes("are allowed"));
    await view(second,"settings");
    const staleFirst = coupled ? await backup(first) : null;
    if (coupled) await view(first,"send");
    stage = "verified ordinary Send and claim";
    await click(first,"review-address");
    await click(first,"confirm-direct");
    await until(async()=>await text(first,"balance")==="0" && await text(second,"balance")==="1");
    assert.equal((await call("wallet_balance")).spendable_sat,1);
    if (principal) {
        stage = "no second spend using old principal";
        const {checkLegacyOnly} = await import("./test-principal.mjs");
        await checkLegacyOnly(context);
        assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:before.swaps+2});
        assert.equal(gifts.size,1);
    }
    const history = await call("wallet_history");
    assert.equal(history.entries.length,1);
    const credited = await call("wallet_receipt",{operation_id:history.entries[0].operation_id});
    assert.deepEqual([credited.status,credited.amount_sat,credited.fee_sat],["credited",1,0]);
    const reference = await first.locator("#activity-list code").first().textContent();
    assert.match(reference,/^[a-f0-9]{32}$/);
    assert.equal(credited.receipt_reference,reference);
    console.log("PASS real consent revoked at commitment, no fallback or mutation; ordinary Send 1 debit, 1 spendable by authenticated MCP");
    async function independentReader(count) {
        if (!process.env.CAS_MCP_PYTHON) return;
        stage = "independent Python reader";
        const verifyReader = oauth.approveReader();
        const child = spawn(process.env.CAS_MCP_PYTHON,["-sB","wallet/agent/test-reader.py"],{
            stdio:["pipe","ignore","ignore"],
            env:{PATH:process.env.PATH,PYTHONPATH:process.env.CAS_MCP_PYTHONPATH??""},
            timeout:25000,
        });
        const finished = once(child,"close");
        child.stdin.on("error",()=>{});
        child.stdin.end(JSON.stringify({url:"https://"+authority+"/mcp",resource:settings.resource,
            issuer:settings.issuer,client:settings.clientId,ca:root+"/server.crt",reference,count}));
        assert.equal((await finished)[0],0);
        verifyReader();
        console.log("PASS Python MCP SDK 401, read-only OAuth, S256, spendable receipt and execution denial");
    }
    await independentReader(1);
    if (gateway) {
        stage = "operator restarts the reader for the return";
        assert(!await second.isVisible("#agent-allowance"));
        await click(second,"lock");
        await second.waitForSelector("#open");
        await call("wallet_balance",{},"unavailable");
        await second.fill("#passphrase",passwords[1]);
        await click(second,"open");
        await view(second,"settings");
        await second.waitForSelector("#agent-connect");
        await call("wallet_info",{},"unavailable");
        await click(second,"agent-disconnect");
        await until(async()=>await text(second,"agent-state")==="Disconnected");
        await call("wallet_info",{},true);
        const next = await gateway.start(settings,true);
        assert(next.principal===pairing.principal && next.secret!==pairing.secret);
        await call("wallet_info",{},"unavailable");
        await second.setInputFiles("#agent-file",{...file,buffer:Buffer.from(JSON.stringify(next))});
        await click(second,"agent-connect");
        await until(async()=> (await text(second,"agent-state")).includes("Read only"));
        assert.equal((await client.listTools()).tools.length,5);
        assert.equal((await call("wallet_info")).remaining_sat,0);
        await call("prepare_payment",request,true);
        console.log("PASS packaged reader over nginx TLS and WSS, unavailable while locked and after unlock, fresh pairing and no inherited allowance");
    }
    stage = "explicit OAuth return consent";
    if (pythonReturn) {
        oauth.approvePythonReturn();
        writer = pythonClient({url:"https://"+authority+"/mcp",resource:settings.resource,
            issuer:settings.issuer,client:settings.clientId,ca:root+"/server.crt",reference});
        await writer.ready();
        assert.equal((await client.listTools()).tools.length,5);
    } else {
        await client.close();
        client = await oauth.connect("wallet:read wallet:prepare wallet:execute");
        assert.equal((await client.listTools()).tools.length,7);
    }
    oauth.verify();
    assert.equal((await call("wallet_info")).remaining_sat,0);
    await call("prepare_payment",request,true);
    stage = "wallet approval";
    await second.click("#agent-allowance summary");
    await second.fill("#agent-destination",addresses[0]);
    await second.fill("#agent-fingerprint","0000000000000000");
    await click(second,"agent-review");
    await until(async()=>await second.isEnabled("#agent-review"));
    assert(!await second.isVisible("#agent-grant"));
    await second.fill("#agent-fingerprint",fingers[0]);
    await click(second,"agent-review");
    await click(second,"agent-grant");
    await until(async()=> (await text(second,"agent-state")).includes("1 sat allowed"));
    stage = "private typed tool execution";
    let prepared;
    if (writer) {
        // The TypeScript session still has read scope only.
        assert.equal((await call("wallet_info")).remaining_sat,0);
        await call("prepare_payment",request,true);
        prepared = await writer.review();
    } else {
        const reviewed = await call("prepare_payment",request);
        assert.deepEqual([reviewed.debit_sat,reviewed.expected_credit_sat,reviewed.fee_sat],[1,1,0]);
        prepared = {operation_id:reviewed.operation_id};
    }
    if (coupled) {
        const staleSecond = await backup(second);
        dropAfterCommit = 1;
        const interrupted = await call("execute_payment",prepared);
        assert.equal(interrupted.status,"reserved");
        assert.equal(dropAfterCommit,-1);
        return coupledRestore({profiles,profile,staleFirst,staleSecond,call,bridge,file,prepared,reference,before});
    }
    if (!writer) {
        const result = await call("execute_payment",prepared);
        assert(["redeemed","pending_collection","reconcile"].includes(result.status));
    }
    await until(async()=>await text(first,"balance")==="1" && await text(second,"balance")==="0");
    const paid = await call("payment_status",prepared);
    assert.equal(paid.status,"redeemed");
    assert.equal(paid.receipt_reference,await first.locator("#activity-list code").first().textContent());
    assert.notEqual(paid.receipt_reference,reference);
    assert.equal((await call("wallet_balance")).reserved_sat,0);
    await writer?.received();
    await click(second,"agent-revoke");
    await until(async()=> (await text(second,"agent-state")).includes("Read only"));
    await call("execute_payment",prepared,true);
    if (writer) {
        await writer.revoked();
        console.log("PASS Python MCP return, separate S256 consent and wallet approval, identical retry, second request and revoked execution denied");
    }
    await click(second,"agent-disconnect");
    await until(async()=>await text(second,"agent-state")==="Disconnected" && !await second.isVisible("#agent-disconnect"));
    await call("wallet_info",{},true);
    if (gateway) {
        stage = "return to read-only after revocation";
        const closed = await gateway.start(settings,false);
        assert.equal((await client.listTools()).tools.length,5);
        await call("wallet_info",{},true);
        await second.setInputFiles("#agent-file",{...file,buffer:Buffer.from(JSON.stringify(closed))});
        await click(second,"agent-connect");
        await until(async()=> (await text(second,"agent-state")).includes("Read only"));
        assert(!await second.isVisible("#agent-allowance"));
        assert.equal((await call("wallet_info")).remaining_sat,0);
        assert.deepEqual(await call("payment_status",prepared),paid);
        await call("execute_payment",prepared,true);
        await call("prepare_payment",{...request,request_id:crypto.randomUUID()},true);
        await click(second,"agent-disconnect");
        await until(async()=>await text(second,"agent-state")==="Disconnected");
        await call("wallet_info",{},true);
        console.log("PASS listener returned to read-only, previous scopes cannot spend, original status available only after fresh pairing");
    }
    stage = "reopen and reconcile";
    await rpc({op:"reopen"});
    for (const [index,page] of profiles.entries()) {
        await view(page,"settings");
        await click(page,"lock");
        await page.waitForSelector("#open");
        await page.reload();
        await click(page,"select-owner");
        await page.fill("#passphrase",passwords[index]);
        await click(page,"open");
        await until(async()=>await page.isVisible("#lock") && await text(page,"balance")===String(1-index));
        const rows = await page.locator("#activity-list li").allTextContents();
        if (principal && index === 0) {
            assert.equal(await text(page,"internal-balance"),"21 other sats excluded. No automatic conversion.");
            assert(rows.pop()?.startsWith("Received 1 satsCashu · 0 sats fee"));
        }
        assert.equal(rows.length,2);
        assert.deepEqual(await page.locator("#activity-list code").allTextContents(),[paid.receipt_reference,reference]);
        for (const row of rows) {
            assert(row.includes("Direct Cashu") && row.includes("0 sats fee"));
        }
    }
    assert.equal(gifts.size,2);
    assert.equal(forbidden.length,0);
    assert(errors.every(([kind,n])=>kind==="second" && n===404));
    const end = await rpc({op:"snapshot"});
    assert.deepEqual(end,{...before,swaps:before.swaps+4});
    if (principal) console.log("PASS 21 legacy sats unspent at 100 ppk, 1 zero-rate sat round trip, 22 backed and outstanding");
    console.log("PASS one-use MCP return and revocation, one debit and credit each after reopening, no reservations, 4 swaps, 0 fees, unchanged backing, no external dispatch");

    if (gateway) return;
    // Separate control outside the measured round trip. Make a later
    // unrelated transfer for the same amount and match the *older* one.
    stage = "equal-value receipt after reopening";
    const sendOne = async (page,to) => {
        await view(page,"send");
        await page.fill("#address",to);
        await page.fill("#address-amount","1");
        await click(page,"review-address");
        await click(page,"confirm-direct");
        await until(async()=>await text(page,"balance")==="0");
    };
    await sendOne(first,addresses[1]);
    await until(async()=>await text(second,"balance")==="1");
    await view(second,"settings");
    await second.setInputFiles("#agent-file",{...file,buffer:Buffer.from(JSON.stringify(bridge.createPairing()))});
    await click(second,"agent-connect");
    await until(async()=> (await text(second,"agent-state")).includes("Read only"));
    const equal = (await call("wallet_history")).entries.filter(e=>e.direction==="received" && e.amount_sat===1);
    assert.equal(equal.length,2);
    assert.notEqual(equal[0].receipt_reference,reference);
    assert.equal(equal[0].receipt_reference,await first.locator("#activity-list code").first().textContent());
    assert.deepEqual(equal.filter(e=>e.receipt_reference===reference),history.entries);
    assert.deepEqual(await call("wallet_receipt",{operation_id:equal[1].operation_id}),credited);
    await independentReader(2);
    console.log("PASS both profiles match the original private receipt with a later unrelated 1 sat credit");

    stage = "expired review on an idle panel";
    if (!await second.locator("#agent-allowance").evaluate(n=>n.open)) await second.click("#agent-allowance summary");
    await second.fill("#agent-destination",addresses[0]);
    await second.fill("#agent-fingerprint",fingers[0]);
    await click(second,"agent-review");
    await click(second,"agent-grant");
    await until(async()=> (await text(second,"agent-state")).includes("1 sat allowed"));
    const expiring = await call("prepare_payment",{...request,request_id:crypto.randomUUID()});
    await second.evaluate(deadline=>{
        const now = Date.now;
        window.resetTime = () => { Date.now=now; };
        Date.now = () => deadline + 1;
        document.dispatchEvent(new Event("visibilitychange"));
    },expiring.expires_at_ms);
    await until(async()=> (await text(second,"agent-state")).includes("new local approval"));
    const expired = await call("wallet_info");
    assert.deepEqual([expired.allowance,expired.remaining_sat],["stale_review",0]);
    await call("execute_payment",{operation_id:expiring.operation_id},true);
    await click(second,"agent-disconnect");
    await until(async()=>await text(second,"agent-state")==="Disconnected" && !await second.isVisible("#agent-disconnect"));
    await second.evaluate(()=>window.resetTime());
    await sendOne(second,addresses[0]);
    await until(async()=>await text(first,"balance")==="1");
    assert.deepEqual(await rpc({op:"snapshot"}),{...before,swaps:8});
    assert.equal(gifts.size,4);
    assert.equal(forbidden.length,0);
    console.log("PASS stale review reports 0 in MCP and requires fresh approval in Settings, separate manual control returned principal");
}

try { await run(); } catch (error) {
    failure(stage,error);
    console.error("Sanitized request diagnostics",JSON.stringify(errors.slice(-4)),forbidden.length);
} finally {
    if (browser) await browser.close();
    if (client) await client.close();
    oauth?.close();
    await writer?.close();
    await gateway?.close();
    if (server) {server.closeAllConnections();server.close();}
    await stopCAS();
    await close().catch(error=>failure("issuer close",error));
}
