"use strict";

const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const assert = require("node:assert/strict");
const {randomBytes} = require("node:crypto");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);
const qrcode = require("../../web/vendor/qrcode.js");
const [root, edge, mintUpstream] = process.argv.slice(2);
const walletOrigin = "https://wallet.fixture.test";
const casOrigin = "https://addresses.example.com";
const mintOrigin = "https://mint.example.com";
const nostr = fs.readFileSync(process.env.CAS_NOSTR_BUNDLE, "utf8");
const assets = process.env.CAS_WALLET_TEST_DIST;
const ownerSecret = Array(32).fill(27);
const passphrase = randomBytes(28).toString("hex");
let signedExports = 0;
let acceptedSwaps = 0;
let swapRequests = 0;
let restores = 0;
let spentOriginals = false;
let unspentOutputs = false;
let firstSwap;
const fault = process.env.CAS_WALLET_TEST_SWAP_FAULT || "after";
const integratedReceive = process.env.CAS_WALLET_TEST_RECEIVE === "yes";
const multipleAccounts = process.env.CAS_WALLET_TEST_ACCOUNTS === "yes";
const mobile = process.env.CAS_WALLET_TEST_MOBILE === "yes";
const screenshots = process.env.CAS_WALLET_TEST_SCREENSHOTS;
assert(["before", "after"].includes(fault));
const expectedRequests = fault === "after" ? 1 : 2;
const meltFault = process.env.CAS_WALLET_TEST_MELT_FAULT;
assert(!meltFault || ["before", "after"].includes(meltFault));
let meltRequests = 0;
let meltQuotes = 0;
let acceptedMelts = 0;
let firstMelt;
let incompleteChangeResponses = 0;

const edgeRequest = (request) => new Promise((resolve, reject) => {
    const url = new URL(request.url());
    const req = http.request({socketPath: edge, path: url.pathname + url.search,
        method: request.method(), headers: request.headers()}, response => {
        const chunks = [];
        response.on("data", chunk => chunks.push(chunk));
        response.on("end", () => resolve({status: response.statusCode, headers: response.headers, body: Buffer.concat(chunks)}));
    });
    req.on("error", reject);
    req.end(request.postDataBuffer() || undefined);
});

async function contextFor(browser, key = ownerSecret) {
    const context = await browser.newContext({serviceWorkers: "block", acceptDownloads: true,
        viewport: mobile ? {width:360,height:780} : {width:1280,height:900},
        isMobile:mobile, hasTouch:mobile});
    await context.addInitScript({content: nostr + `
        if ([${JSON.stringify(walletOrigin)},${JSON.stringify(casOrigin)}].includes(location.origin)) {
            window.fixtureSelectOwner=bytes=>{
                const signer=Uint8Array.from(bytes);
                window.nostr={getPublicKey:async()=>NostrTools.getPublicKey(signer),signEvent:async event=>NostrTools.finalizeEvent(event,signer)};
            };
            window.fixtureSelectOwner(${JSON.stringify(key)});
        }`});
    await context.route("**/*", async route => {
        const request = route.request();
        const url = new URL(request.url());
        if (url.origin === walletOrigin) {
            const files = {"/": ["index.html", "text/html"], "/wallet.js": ["wallet.js","text/javascript"],
                "/wallet.css":["wallet.css", "text/css"]};
            const asset = files[url.pathname];
            if (asset) return route.fulfill({contentType:asset[1],body:fs.readFileSync(assets+"/"+asset[0]),
                headers:{"content-security-policy":fs.readFileSync(assets+"/CONTENT-SECURITY-POLICY.txt","utf8").trim()}});
        }
        if (url.origin === casOrigin) {
            if (url.pathname === "/api/v1/inbox/export" && request.method() === "POST") {
                assert.match(request.headers().authorization, /^Nostr /);
                signedExports++;
            }
            return route.fulfill(await edgeRequest(request));
        }
        if (url.origin === mintOrigin && url.pathname.startsWith("/v1/")) {
            const cors = {"access-control-allow-origin":walletOrigin,"access-control-allow-methods":"GET, POST, OPTIONS",
                "access-control-allow-headers":"content-type"};
            if (request.method() === "OPTIONS") return route.fulfill({status:204,headers:cors});
            const body = request.postDataBuffer();
            if (url.pathname === "/v1/swap") {
                swapRequests++;
                if (swapRequests === 1) {
                    firstSwap = body;
                    if (fault === "before") return route.abort("failed");
                } else {
                    assert(body.equals(firstSwap), "retry changed the saved swap request");
                }
            }
            if (url.pathname === "/v1/melt/quote/bolt11" && request.method() === "POST") meltQuotes++;
            if (url.pathname === "/v1/melt/bolt11") {
                assert(meltFault);
                meltRequests++;
                if (meltRequests === 1) {
                    firstMelt = body;
                    if (meltFault === "before") return route.abort("failed");
                } else {
                    assert(body.equals(firstMelt), "retry changed the saved confirmed melt");
                }
            }
            const result = await fetch(new URL(url.pathname + url.search,mintUpstream), {
                method:request.method(), body:body || undefined,
                headers:body ? {"content-type":"application/json"} : {},
            });
            const data = Buffer.from(await result.arrayBuffer());
            if (url.pathname === "/v1/swap" && result.ok) {
                acceptedSwaps++;
                if (fault === "after" && acceptedSwaps === 1) return route.abort("failed");
            }
            if (url.pathname === "/v1/melt/bolt11" && result.ok) {
                acceptedMelts++;
                assert.equal(JSON.parse(data).state, "PENDING");
                if (meltFault === "after" && acceptedMelts === 1) return route.abort("failed");
            }
            if (url.pathname === "/v1/restore" && result.ok) {
                const reply = JSON.parse(data);
                if (meltFault && fs.existsSync(root+"/melt-ready") && reply.outputs?.length &&
                    incompleteChangeResponses === 0) {
                    incompleteChangeResponses++;
                    return route.fulfill({status:200,headers:cors,contentType:"application/json",
                        body:JSON.stringify({outputs:reply.outputs,signatures:[]})});
                }
                if (reply.outputs?.length && reply.outputs.length === reply.signatures?.length) restores++;
            }
            if (url.pathname === "/v1/checkstate" && result.ok && acceptedSwaps) {
                const {states} = JSON.parse(data);
                spentOriginals ||= states?.some(record => record.state === "SPENT");
                unspentOutputs ||= states?.some(record => record.state === "UNSPENT");
            }
            return route.fulfill({status:result.status,headers:cors,contentType:"application/json",body:data});
        }
        return route.abort();
    });
    return context;
}

async function openWallet(page, existing) {
    await page.goto(walletOrigin);
    if (multipleAccounts) await page.getByRole("button",{name:"Use current signer account"}).click();
    await page.getByLabel("Wallet passphrase").fill(passphrase);
    await page.getByRole("button",{name:existing ? "Unlock wallet" : "Create wallet"}).click();
    await page.getByRole("region",{name:"Unlocked wallet"}).waitFor({timeout:7000})
        .catch(async () => { throw new Error("Wallet open failed: " + await page.locator("#status").textContent()); });
}
async function paste(page, token) {
    await page.getByLabel("Token exported from your signed CAS inbox").fill(token);
    await page.getByRole("button",{name:"Import token"}).click();
}

async function screenshot(page, state) {
    assert(await page.evaluate(() => document.documentElement.scrollWidth === innerWidth), "Wallet page overflow");
    if (!screenshots) return;
    await page.screenshot({path:path.join(screenshots,`${mobile ? "mobile" : "desktop"}-${state}.png`),
        mask:[page.locator("#active-owner"),page.locator("#request"),page.locator("#token"),
            page.locator("#invoice"),page.locator("#address-status"),page.locator("#receive-qr")]});
}

async function qrImage(page, text) {
    const qr = qrcode(0, "M");
    qr.addData(text);
    qr.make();
    const modules = qr.getModuleCount();
    const pixels = Array.from({length: modules}, (_, row) => Array.from({length: modules}, (_, column) => qr.isDark(row,column)));
    const encoded = await page.evaluate(matrix => {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = (matrix.length + 8) * 5;
        const context = canvas.getContext("2d");
        context.fillStyle = "white";
        context.fillRect(0,0,canvas.width,canvas.height);
        context.fillStyle = "black";
        matrix.forEach((row,y) => row.forEach((dark,x) => { if (dark) context.fillRect((x+4)*5,(y+4)*5,5,5); }));
        return canvas.toDataURL().split(",")[1];
    },pixels);
    return {name:"invoice.png",mimeType:"image/png",buffer:Buffer.from(encoded,"base64")};
}
async function waitForFile(name) {
    for (let i=0; !fs.existsSync(root+"/"+name); i++) {
        if (i>450) throw new Error("Fixture milestone not available: "+name);
        await new Promise(resolve=>setTimeout(resolve,100));
    }
}

async function spendInBrowser(wallet, secondTab) {
    const invoice = fs.readFileSync(root+"/spend-invoice", "utf8");
    const review = async () => {
        await wallet.getByLabel("BOLT11 invoice").fill(invoice);
        await wallet.getByRole("button",{name:"Review payment"}).click();
        await wallet.getByRole("button",{name:"Confirm payment"}).waitFor()
            .catch(async()=>{throw new Error("Melt review failed: "+await wallet.locator("#status").textContent());});
    };
    await wallet.getByLabel("Read invoice from a QR image").setInputFiles(await qrImage(wallet,invoice));
    await wallet.getByRole("status").filter({hasText:"QR read"}).waitFor();
    assert.equal(await wallet.getByLabel("BOLT11 invoice").inputValue(),invoice);
    assert.equal(meltRequests,0,"QR scan attempted to pay");
    await review();
    await screenshot(wallet,"spend-review");
    for (const [id,value] of [["spend-amount","8"],["spend-reserve","4"],["spend-input-fee","1"],["spend-maximum","13"]]) {
        assert.equal(await wallet.locator("#"+id).textContent(), value);
    }
    assert.equal(meltRequests,0,"review attempted to pay");
    await wallet.getByRole("button",{name:"Cancel review"}).click();
    assert.equal(await wallet.locator("#balance").textContent(),"14");
    await review();
    await wallet.getByRole("button",{name:"Confirm payment"}).click();
    await wallet.getByRole("status").filter({hasText:"Lightning payment pending"}).waitFor();
    await screenshot(wallet,"spend-pending");
    assert.equal(await wallet.locator("#balance").textContent(),"0");
    assert.equal(acceptedMelts,meltFault==="after" ? 1 : 0);
    await openWallet(wallet,true);
    await openWallet(secondTab,true);
    await wallet.getByRole("button",{name:"Check pending payment"}).click();
    if (meltFault === "before") {
        await wallet.getByRole("button",{name:"Retry saved payment"}).waitFor();
        assert.equal(meltRequests,1,"a read-only check resubmitted the melt");
        await wallet.getByRole("button",{name:"Retry saved payment"}).click();
    }
    await wallet.getByRole("status").filter({hasText:"Lightning payment pending"}).waitFor();
    assert.equal(acceptedMelts,1);
    assert.equal(meltRequests,meltFault==="before" ? 2 : 1);
    fs.closeSync(fs.openSync(root+"/settle-melt","wx",0o600));
    await waitForFile("melt-ready");
    const incomplete = wallet.waitForResponse(response => new URL(response.url()).pathname === "/v1/restore");
    await wallet.getByRole("button",{name:"Check pending payment"}).click();
    await incomplete;
    await wallet.waitForFunction(()=>!document.querySelector("#spend-check").disabled);
    assert.equal(await wallet.locator("#balance").textContent(),"0");
    assert.equal(incompleteChangeResponses,1,"incomplete change was not exercised");
    await Promise.all([wallet,secondTab].map(page=>page.getByRole("button",{name:"Check pending payment"}).click()));
    await Promise.all([wallet,secondTab].map(page=>page.waitForFunction(()=>document.querySelector("#balance").textContent==="4")));
    assert.equal(meltRequests,meltFault==="before" ? 2 : 1);
    await openWallet(wallet,true);
    assert.equal(await wallet.locator("#balance").textContent(),"4");
    assert.match(await wallet.locator("#activity-list li").first().textContent(),/Sent 8 sats.*Lightning · 2 sats fee/);
    assert.equal(await wallet.locator("#activity-list time").count(),2);
    await wallet.getByLabel("BOLT11 invoice").fill(invoice);
    await wallet.getByRole("button",{name:"Review payment"}).click();
    await wallet.getByRole("status").filter({hasText:"already paid by this wallet"}).waitFor();
    assert.equal(meltQuotes,2,"duplicate invoice reached the mint");
    console.log(JSON.stringify({melt_fault:meltFault,invoice_sats:8,maximum_lightning_fee:4,mint_input_fee:1,
        change_sats:4,recovery_survives_reload:true,one_accepted_melt:acceptedMelts,byte_identical_retry:meltFault==="before",
        repeated_invoice_denied:true,incomplete_change_held:true}));
}

(async () => {
    const browser = await chromium.launch({headless:true,args:["--disable-background-networking"]});
    try {
        if (!multipleAccounts) {
            const wrong = await contextFor(browser, Array(32).fill(28));
            const denied = await wrong.newPage();
            await denied.goto(walletOrigin);
            await denied.getByLabel("Wallet passphrase").fill(passphrase);
            await denied.getByRole("button",{name:"Create wallet"}).click();
            await denied.getByRole("status").filter({hasText:"configured NIP-07 owner"}).waitFor();
            assert(!(await denied.locator("#wallet").isVisible()));
            await wrong.close();
        }

        const context = await contextFor(browser);
        const wallet = await context.newPage();
        await openWallet(wallet,false);
        await screenshot(wallet,"opening");
        const request = await wallet.locator("#request").inputValue();
        assert.match(request,/^CREQB/);
        await wallet.getByRole("button",{name:"Show receive QR"}).click();
        await wallet.getByRole("img",{name:"Reusable locked Cashu request QR"}).waitFor();
        assert.ok(await wallet.locator("#receive-qr").evaluate(canvas => canvas.width > 100));
        await wallet.getByRole("button",{name:"Hide receive QR"}).click();
        assert.equal(await wallet.locator("#receive-qr").isHidden(),true);
        await openWallet(wallet,true);
        assert.equal(await wallet.locator("#request").inputValue(),request);

        const cas = await context.newPage();
        let alias;
        if (integratedReceive) {
            await wallet.getByRole("button",{name:"Load Lightning address"}).click();
            await wallet.locator("#wallet-fingerprint").waitFor();
            assert.match(await wallet.locator("#wallet-fingerprint").textContent(),/^[0-9a-f]{16}$/);
            await wallet.getByRole("button",{name:"Confirm and sign"}).click();
            await wallet.getByRole("status").filter({hasText:"Lightning address ready."}).waitFor();
            alias = (await wallet.locator("#address-status").textContent()).split("@")[0];
            await cas.goto(casOrigin+"/cas");
            await openWallet(wallet,true);
            await wallet.getByRole("button",{name:"Load Lightning address"}).click();
            await wallet.getByText(alias + "@addresses.example.com",{exact:true}).waitFor();
        } else {
            await cas.goto(casOrigin+"/cas/setup");
            await cas.locator("#wallet-request").fill(request);
            await cas.getByRole("button",{name:"Preview wallet",exact:true}).click();
            await cas.locator("#fingerprint").waitFor();
            await cas.getByRole("button",{name:"Confirm and sign"}).click();
            await cas.getByRole("status").filter({hasText:"Address saved."}).waitFor();
            alias = (await cas.locator("#saved-address").textContent()).split("@")[0];
        }
        const invoice = await cas.evaluate(async alias => {
            const discovery = await fetch("/.well-known/lnurlp/"+encodeURIComponent(alias)).then(response=>response.json());
            if (discovery.tag !== "payRequest") throw new Error("LNURL discovery failed");
            const callback = new URL(discovery.callback);
            if (callback.origin !== location.origin) throw new Error("Unexpected callback origin");
            callback.searchParams.set("amount","15000");
            const reply = await fetch(callback);
            const payment = await reply.json();
            if (!reply.ok || typeof payment.pr !== "string") {
                throw new Error("CAS fixture callback returned " + reply.status + (payment.status === "ERROR" ? " (LNURL error)" : ""));
            }
            return payment.pr;
        },alias);
        assert.match(invoice,/^lnbc/);
        fs.closeSync(fs.openSync(root+"/invoice-ready","wx",0o600));
        await waitForFile("issuance-ready");
        let token;
        if (integratedReceive) {
            await wallet.getByRole("button",{name:"Load Lightning payments"}).click();
            await wallet.getByText("Ecash issued",{exact:false}).waitFor();
            const exported = wallet.waitForResponse(response=>new URL(response.url()).pathname==="/api/v1/inbox/export" && response.request().method()==="POST");
            await wallet.getByRole("button",{name:"Claim payment",exact:true}).click();
            const result = await exported;
            assert.equal(result.status(),200);
            token = (await result.json()).token;
            assert.equal(await wallet.locator("#token").inputValue(),"");
        } else {
            await cas.goto(casOrigin+"/cas/inbox");
            await cas.getByRole("button",{name:"Sign to view payments"}).click();
            await cas.getByText("Ecash issued",{exact:false}).waitFor();
            const exported = cas.waitForResponse(response=>new URL(response.url()).pathname==="/api/v1/inbox/export");
            await cas.getByRole("button",{name:"Export unspent ecash"}).click();
            assert.equal((await exported).status(),200);
            await cas.locator("#export-token").waitFor();
            token = await cas.locator("#export-token").inputValue();
            await paste(wallet,token);
        }
        assert.match(token,/^cashu[AB]/);
        assert.equal(signedExports,1);

        await wallet.getByRole("status").filter({hasText:"Import pending"}).waitFor({timeout:8000})
            .catch(async()=>{throw new Error("Import step failed: "+await wallet.locator("#status").textContent());});
        assert.equal(acceptedSwaps,fault === "after" ? 1 : 0);
        assert.equal(await wallet.locator("#balance").textContent(),"0");
        await openWallet(wallet,true);
        const secondTab = await context.newPage();
        await openWallet(secondTab,true);
        await Promise.all([wallet,secondTab].map(page=>page.getByRole("button",{name:"Recover pending import"}).click()));
        await Promise.all([wallet,secondTab].map(page=>page.waitForFunction(()=>document.querySelector("#balance").textContent==="14")));
        assert(spentOriginals && unspentOutputs && restores === (fault === "after" ? 1 : 0));
        assert.equal(acceptedSwaps,1);
        assert.equal(swapRequests,expectedRequests);

        await Promise.all([wallet,secondTab].map(page=>paste(page,token)));
        await Promise.all([wallet,secondTab].map(page=>page.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor()));
        assert.equal(swapRequests,expectedRequests);
        const next = wallet.waitForEvent("download");
        await wallet.getByRole("button",{name:"Download backup"}).click();
        const backup = await next;
        const encrypted = fs.readFileSync(await backup.path());
        assert(!encrypted.includes(Buffer.from(token)));
        const restored = await contextFor(browser);
        const page = await restored.newPage();
        await page.goto(walletOrigin);
        if (multipleAccounts) await page.getByRole("button",{name:"Use current signer account"}).click();
        await page.getByLabel("Wallet passphrase").fill("incorrect passphrase");
        await page.getByLabel("Wallet backup file").setInputFiles(await backup.path());
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.getByRole("status").filter({hasText:"Backup could not be restored"}).waitFor();
        await screenshot(page,"restore-refused");
        await page.getByLabel("Wallet passphrase").fill(passphrase);
        await page.getByLabel("Wallet backup file").setInputFiles(await backup.path());
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.waitForFunction(()=>document.querySelector("#balance").textContent==="14");
        assert.equal(await page.locator("#activity-list li").count(),1);
        assert.match(await page.locator("#activity-list li").textContent(),/Received 14 sats/);
        await paste(page,token);
        await page.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor();
        assert.equal(swapRequests,expectedRequests);
        if (multipleAccounts) {
            await wallet.evaluate(() => window.fixtureSelectOwner(Array(32).fill(28)));
            await wallet.getByRole("button",{name:"Use current signer account"}).click();
            await wallet.getByLabel("Wallet passphrase").fill(passphrase);
            await wallet.getByLabel("Wallet backup file").setInputFiles(await backup.path());
            await wallet.getByRole("button",{name:"Restore backup"}).click();
            await wallet.getByRole("status").filter({hasText:"Backup could not be restored"}).waitFor();
            await wallet.getByLabel("Wallet passphrase").fill(passphrase);
            await wallet.getByRole("button",{name:"Create wallet"}).click();
            await wallet.getByRole("region",{name:"Unlocked wallet"}).waitFor();
            assert.equal(await wallet.locator("#balance").textContent(),"0");
            assert.equal(await wallet.locator("#activity-list li").count(),0);
            assert.notEqual(await wallet.locator("#request").inputValue(),request);
            await wallet.evaluate(bytes => window.fixtureSelectOwner(bytes),ownerSecret);
            await wallet.getByRole("button",{name:"Use current signer account"}).click();
            await wallet.getByLabel("Wallet passphrase").fill(passphrase);
            await wallet.getByRole("button",{name:"Unlock wallet"}).click();
            await wallet.getByRole("region",{name:"Unlocked wallet"}).waitFor();
            assert.equal(await wallet.locator("#balance").textContent(),"14");
            assert.equal(await wallet.locator("#activity-list li").count(),1);
            assert.equal(await wallet.locator("#request").inputValue(),request);
            console.log("Two signer accounts kept independent wallet keys and balances. Cross-account backup restore denied.");
        }
        console.log(JSON.stringify({wrong_owner_denied:true,nip98_export:true,integratedReceive,fault,
            accepted_swaps:acceptedSwaps,swap_requests:swapRequests,nut09_recoveries:restores,original_proofs_spent:spentOriginals,
            new_proofs_unspent:unspentOutputs,
            net_sats:14,parallel_duplicate_credit_sats:0,encrypted_backup_restored:true,wrong_backup_passphrase_denied:true}));
        if (meltFault) await spendInBrowser(wallet,secondTab);
    } finally { await browser.close(); }
})().catch(error => {
    console.error(error.message);
    console.error(error.stack?.split("\n").slice(1,4).join("\n"));
    process.exitCode = 1;
});
