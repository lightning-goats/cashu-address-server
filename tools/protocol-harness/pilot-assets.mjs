// Test-only HTTPS origin for exercising the PWA, including the real worker.
// Only generated identities, disposable wallet state and loopback sockets.
import {strict as assert} from "node:assert";
import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {once} from "node:events";
import {lstatSync,readFileSync,readdirSync,renameSync} from "node:fs";
import {createServer} from "node:https";

const types = new Map([
    ["index.html","text/html"],["wallet-offline.html","text/html"],
    ["wallet.js","text/javascript"],["wallet-sw.js","text/javascript"],
    ["wallet.css","text/css"],["wallet.webmanifest","application/manifest+json"],
    ["wallet-icon-192.png","image/png"],["wallet-icon-512.png","image/png"],
]);

export async function walletOrigin({owners,signer,host,relay}) {
    const retirement=readFileSync("wallet/operator/retire-worker.js");
    assert.equal(createHash("sha256").update(retirement).digest("hex"),
        "2fbba7b6c4f392bf23d42ec56087c72d60e2f20c62f71d284378ba32909f0556");
    // Two disposable runtime builds, with their own CSP and settings. The
    // restricted one has no private bridge compiled into the wallet.
    function assemble(name,privateAgent,expected) {
        const env = {PATH:process.env.PATH, HOME:process.env.HOME,
            WALLET_RUNTIME_CONFIG:"yes", WALLET_MULTIPLE_ACCOUNTS:"yes", WALLET_CAS_RECEIVE:"yes",
            WALLET_AUTOMATIC_INBOX:"yes", WALLET_INTERNAL_ONLY:"yes", WALLET_DIRECT_CASHU:"yes",
            WALLET_DELIVERY_RELAY:relay};
        if (privateAgent) env.WALLET_AGENT_BRIDGE="wss://"+host+"/wallet-link";
        execFileSync(process.execPath,["build.mjs"],{env,stdio:"pipe",cwd:"wallet"});
        const dist="wallet/"+name+"/";
        renameSync("wallet/dist",dist);
        const csp=readFileSync(dist+"CONTENT-SECURITY-POLICY.txt","utf8").trim();
        assert.equal(csp.includes(host),privateAgent);
        const runtime={owner:owners[0],relay,multipleAccounts:true,directCashu:true,internalOnly:true,
            privateAgent,automaticInbox:true,deliverySigner:signer};
        const script=readFileSync(dist+"wallet.js");
        assert.equal(script.includes(host),privateAgent);
        const digest=createHash("sha256").update(script).digest("hex");
        console.log("Built isolated",name,"wallet.js",digest);
        const inventory = readdirSync(dist).sort().map(path=>{
            assert(lstatSync(dist+path).isFile() && /^[A-Za-z0-9.-]+$/.test(path));
            return createHash("sha256").update(readFileSync(dist+path)).digest("hex")+"  "+path+"\n";
        }).join("");
        const hash=createHash("sha256").update(inventory).digest("hex");
        assert.equal(hash,expected);
        console.log("Static file inventory",name,hash);
        return {dist,csp,runtime};
    }
    const candidate=assemble("with-link",true,"c4eda0c6f3dfd2f20e8d3cb4d18c55ac704b264f82a206ceb74ce6dff93b3a9a");
    const fallback=assemble("without-link",false,"3bd499b522c0e6514e8104819466063f72ee9488413ed783a547759ecd249d13");
    let release=candidate, retiring=false;

    const tls={cert:readFileSync("server.crt"),key:readFileSync("server.key")};
    const server=createServer(tls,(req,res)=>{
        if (req.method!=="GET" || req.headers.host!=="wallet.lightning-goats.com" ||
            req.socket.servername!==req.headers.host) {
            return res.writeHead(421).end();
        }
        res.setHeader("cache-control","no-store");
        if (req.url==="/new") return res.writeHead(200,{"content-type":"text/html"}).end("<!doctype html>");
        const {dist,csp,runtime}=release;
        res.setHeader("content-security-policy",csp);
        if (req.url==="/wallet-config.json") {
            return res.writeHead(200,{"content-type":"application/json"}).end(JSON.stringify(runtime));
        }
        const path=req.url==="/"?"index.html":req.url.slice(1);
        if (!types.has(path)) return res.writeHead(404).end();
        const data=retiring && path==="wallet-sw.js"?retirement:readFileSync(dist+path);
        res.writeHead(200,{"content-type":types.get(path)}).end(data);
    });
    server.listen(0,"127.0.0.1");
    await once(server,"listening");
    return {
        authority:"127.0.0.1:"+server.address().port,
        candidate,fallback,
        activate(code,settings=code) { release={...code,runtime:settings.runtime}; },
        retire() { retiring=true; },
        close() { server.close(); server.closeAllConnections(); },
    };
}

export async function checkCache(page) {
    await page.waitForFunction(()=>Boolean(navigator.serviceWorker.controller),null,{timeout:10000});
    assert.deepEqual(await page.evaluate(async()=>{
        const names=await caches.keys();
        const entries=await Promise.all(names.map(async name=>
            (await (await caches.open(name)).keys()).map(req=>req.url)));
        return entries.flat();
    }),["https://wallet.lightning-goats.com/wallet-offline.html"]);
}

export async function retireWorker(page) {
    await page.evaluate(async()=>{
        const registration=await navigator.serviceWorker.getRegistration();
        if (!registration) throw Error("expected a registered worker");
        await registration.update();
    });
    await page.waitForFunction(async()=>!(await caches.keys()).length &&
        !(await navigator.serviceWorker.getRegistrations()).length,null,{timeout:10000});
}
