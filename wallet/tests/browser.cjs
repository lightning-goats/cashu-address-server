"use strict";

const fs = require("node:fs");
const http = require("node:http");
const assert = require("node:assert/strict");
const {randomBytes} = require("node:crypto");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);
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
assert(["before", "after"].includes(fault));
const expectedRequests = fault === "after" ? 1 : 2;
const meltFault = process.env.CAS_WALLET_TEST_MELT_FAULT;
assert(!meltFault || ["before", "after"].includes(meltFault));
let meltRequests = 0;
let meltQuotes = 0;
let acceptedMelts = 0;
let firstMelt;
let incompleteChangeResponses = 0;
let sendPhase = false;
let sendRequests = 0;
let acceptedSends = 0;
let savedSend;
let failCheckstate = false;
let addressReply = "valid";
let redirectFollowed = false;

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
    const context = await browser.newContext({serviceWorkers: "block", acceptDownloads: true});
    await context.addInitScript({content: nostr + `
        if ([${JSON.stringify(walletOrigin)},${JSON.stringify(casOrigin)}].includes(location.origin)) {
            const signer=Uint8Array.from(${JSON.stringify(key)});
            window.nostr={getPublicKey:async()=>NostrTools.getPublicKey(signer),signEvent:async event=>NostrTools.finalizeEvent(event,signer)};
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
            if (url.pathname === "/api/v1/inbox/export") {
                assert.match(request.headers().authorization, /^Nostr /);
                signedExports++;
            }
            return route.fulfill(await edgeRequest(request));
        }
        if (url.origin === "https://tip.example.com") {
            assert.equal(request.method(),"GET");
            assert(!request.headers().authorization && !request.headers().cookie);
            const headers = {"access-control-allow-origin":walletOrigin};
            const fixture = JSON.parse(fs.readFileSync(root+"/address-fixture.json","utf8"));
            if (url.pathname === "/.well-known/lnurlp/sat") {
                if (addressReply === "redirect") {
                    return route.fulfill({status:302,headers:{...headers,location:"https://tip.example.com/redirected"}});
                }
                return route.fulfill({headers:addressReply === "cors" ? {"access-control-allow-origin":"https://wrong.example.com"} : headers,
                    json:{tag:"payRequest",minSendable:2000,maxSendable:50000,metadata:fixture.metadata,
                        callback:"https://tip.example.com/pay?route=fixture"}});
            }
            if (url.pathname === "/redirected") redirectFollowed = true;
            if (url.pathname === "/pay") {
                assert.equal(url.searchParams.get("amount"),"8000");
                assert.equal(url.searchParams.get("route"),"fixture");
                return route.fulfill({headers,json:{pr:fixture[addressReply==="valid" ? "invoice" : addressReply],routes:[]}});
            }
            return route.abort();
        }
        if (url.origin === mintOrigin && url.pathname.startsWith("/v1/")) {
            const cors = {"access-control-allow-origin":walletOrigin,"access-control-allow-methods":"GET, POST, OPTIONS",
                "access-control-allow-headers":"content-type"};
            if (request.method() === "OPTIONS") return route.fulfill({status:204,headers:cors});
            const body = request.postDataBuffer();
            if (url.pathname === "/v1/checkstate" && failCheckstate) return route.abort("failed");
            if (url.pathname === "/v1/swap" && sendPhase) {
                sendRequests++;
                if (sendRequests === 1) {
                    savedSend = body;
                    if (meltFault === "before") return route.abort("failed");
                } else {
                    assert(body.equals(savedSend), "retry changed the saved Cashu send");
                }
            } else if (url.pathname === "/v1/swap") {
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
            if (url.pathname === "/v1/swap" && result.ok && sendPhase) {
                acceptedSends++;
                if (meltFault === "after" && acceptedSends === 1) return route.abort("failed");
            } else if (url.pathname === "/v1/swap" && result.ok) {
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
    await page.getByLabel("Wallet passphrase").fill(passphrase);
    await page.getByRole("button",{name:existing ? "Unlock wallet" : "Create wallet"}).click();
    await page.getByRole("region",{name:"Unlocked wallet"}).waitFor({timeout:7000})
        .catch(async () => { throw new Error("Wallet open failed: " + await page.locator("#status").textContent()); });
}
async function paste(page, token) {
    await page.getByLabel("Token exported from your signed CAS inbox").fill(token);
    await page.getByRole("button",{name:"Import token"}).click();
}
async function waitForFile(name) {
    for (let i=0; !fs.existsSync(root+"/"+name); i++) {
        if (i>450) throw new Error("Fixture milestone not available: "+name);
        await new Promise(resolve=>setTimeout(resolve,100));
    }
}

async function spendInBrowser(wallet, secondTab) {
    const invoice = fs.readFileSync(root+"/spend-invoice", "utf8");
    const lookup = async () => {
        await wallet.getByLabel("Lightning Address",{exact:true}).fill("sat@tip.example.com");
        await wallet.getByLabel("Lightning Address amount (sats)",{exact:true}).fill("8");
        await wallet.getByRole("button",{name:"Look up address and review"}).click();
    };
    if (meltFault === "after") {
        for (const [fault,message] of [
            ["wrong_amount","amount or metadata does not match"],
            ["wrong_metadata","amount or metadata does not match"],
            ["redirect","redirected"],
            ["cors","block browser access (CORS)"],
        ]) {
            addressReply = fault;
            await lookup();
            await wallet.getByRole("status").filter({hasText:message}).waitFor({timeout:10000})
                .catch(async()=>{throw new Error("LNURL " + fault + " check: " + await wallet.locator("#status").textContent());});
            assert(!(await wallet.getByRole("button",{name:"Confirm payment"}).isVisible()));
        }
        assert(!redirectFollowed && meltQuotes===0 && meltRequests===0);
        addressReply = "valid";
    }
    const review = async () => {
        if (meltFault === "after") {
            await lookup();
            await wallet.getByText("sat@tip.example.com · Disposable browser recipient").waitFor();
        } else {
            await wallet.getByLabel("BOLT11 invoice").fill(invoice);
            await wallet.getByRole("button",{name:"Review payment"}).click();
        }
        await wallet.getByRole("button",{name:"Confirm payment"}).waitFor()
            .catch(async()=>{throw new Error("Melt review failed: "+await wallet.locator("#status").textContent());});
    };
    await review();
    for (const [id,value] of [["spend-amount","8"],["spend-reserve","4"],["spend-input-fee","1"],["spend-maximum","13"]]) {
        assert.equal(await wallet.locator("#"+id).textContent(), value);
    }
    assert.equal(meltRequests,0,"review attempted to pay");
    await wallet.getByRole("button",{name:"Cancel review"}).click();
    assert.equal(await wallet.locator("#balance").textContent(),"14");
    await review();
    await wallet.getByRole("button",{name:"Confirm payment"}).click();
    await wallet.getByRole("status").filter({hasText:"Lightning payment pending"}).waitFor();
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
    await wallet.getByLabel("BOLT11 invoice").fill(invoice);
    await wallet.getByRole("button",{name:"Review payment"}).click();
    await wallet.getByRole("status").filter({hasText:"already paid by this wallet"}).waitFor();
    assert.equal(meltQuotes,2,"duplicate invoice reached the mint");
    console.log(JSON.stringify({melt_fault:meltFault,invoice_sats:8,maximum_lightning_fee:4,mint_input_fee:1,
        change_sats:4,recovery_survives_reload:true,one_accepted_melt:acceptedMelts,byte_identical_retry:meltFault==="before",
        repeated_invoice_denied:true,incomplete_change_held:true,lnurl_checks:meltFault==="after"}));
}

async function downloadBackup(page) {
    const next = page.waitForEvent("download");
    await page.getByRole("button",{name:"Download backup"}).click();
    const file = root + "/backup-" + randomBytes(12).toString("hex") + ".caswallet";
    await (await next).saveAs(file);
    return file;
}

async function restoreBackup(browser, path) {
    const context = await contextFor(browser);
    const page = await context.newPage();
    await page.goto(walletOrigin);
    await page.getByLabel("Wallet passphrase").fill(passphrase);
    await page.getByLabel("Wallet backup file").setInputFiles(path);
    await page.getByRole("button",{name:"Restore backup"}).click();
    await page.getByText("Backup restored. Resolve any pending operation").waitFor();
    assert.equal(await page.locator("#balance").textContent(),"0");
    return {context,page};
}

async function sendInBrowser(browser, context, wallet) {
    const stale = await downloadBackup(wallet);
    sendPhase = true;
    await wallet.getByLabel("Cashu token amount (sats)").fill("2");
    await wallet.getByRole("button",{name:"Review token"}).click();
    await wallet.getByRole("button",{name:"Create bearer token"}).waitFor();
    assert.equal(await wallet.locator("#send-review-amount").textContent(),"2");
    assert.equal(await wallet.locator("#send-review-fee").textContent(),"1");
    assert.equal(sendRequests,0);
    await wallet.getByRole("button",{name:"Create bearer token"}).click();
    await wallet.getByRole("status").filter({hasText:"Cashu send pending"}).waitFor();
    assert.equal(await wallet.locator("#balance").textContent(),"0");
    const pendingBackup = await downloadBackup(wallet);
    await context.close(); // Fence the old profile before using its copy.
    const pending = await restoreBackup(browser,pendingBackup);
    let page = pending.page;
    await page.getByRole("button",{name:"Check pending send"}).click();
    if (meltFault === "before") {
        await page.getByRole("button",{name:"Retry saved send"}).waitFor();
        assert.equal(sendRequests,1);
        await page.getByRole("button",{name:"Retry saved send"}).click();
    }
    await page.getByRole("status").filter({hasText:"Bearer token saved"}).waitFor();
    assert.equal(acceptedSends,1);
    assert.equal(sendRequests,meltFault==="before" ? 2 : 1);
    await page.getByRole("button",{name:"Check restored proofs"}).click();
    await page.waitForFunction(()=>document.querySelector("#balance").textContent==="1");
    await page.getByRole("button",{name:"Show saved token"}).click();
    await page.getByLabel("Bearer Cashu token").waitFor();
    const token = await page.getByLabel("Bearer Cashu token").inputValue();
    assert.match(token,/^cashuB/);
    const completed = await downloadBackup(page);
    await pending.context.close();
    const restored = await restoreBackup(browser,completed);
    page = restored.page;
    await page.getByRole("button",{name:"Check restored proofs"}).click();
    await page.waitForFunction(()=>document.querySelector("#balance").textContent==="1");
    await page.getByRole("button",{name:"Show saved token"}).click();
    await page.getByLabel("Bearer Cashu token").waitFor();
    assert.equal(await page.getByLabel("Bearer Cashu token").inputValue(),token);
    const {getDecodedToken, Mint, Wallet} = await import("@cashu/cashu-ts");
    const recipient = new Wallet(new Mint(mintUpstream.slice(0,-1)));
    await recipient.loadMint();
    const received = getDecodedToken(token,recipient.keyChain.getKeysets());
    assert.equal(received.mint,mintOrigin);
    assert.equal(received.proofs.reduce((n,proof)=>n+proof.amount,0),2);
    for (const proof of received.proofs) assert.match(proof.secret,/^[0-9a-f]{64}$/);
    // Use the recipient's disposable mint transport for the same fixture origin.
    const result = await recipient.receive({...received,mint:mintUpstream.slice(0,-1)},{requireDleq:true});
    assert.equal(result.reduce((n,proof)=>n+proof.amount,0),1);
    await page.getByRole("button",{name:"Show saved token"}).click();
    await page.getByRole("status").filter({hasText:"could not be confirmed unspent"}).waitFor();
    assert(await page.getByLabel("Bearer Cashu token").isHidden());
    await restored.context.close();

    const old = await restoreBackup(browser,stale);
    assert(await old.page.getByRole("button",{name:"Review token"}).isHidden());
    assert(await old.page.getByRole("button",{name:"Review payment"}).isHidden());
    failCheckstate = true;
    await old.page.getByRole("button",{name:"Check restored proofs"}).click();
    await old.page.getByRole("status").filter({hasText:"could not be completed"}).waitFor();
    assert(await old.page.getByRole("button",{name:"Review token"}).isHidden());
    failCheckstate = false;
    await old.page.getByRole("button",{name:"Check restored proofs"}).click();
    await old.page.getByRole("status").filter({hasText:"Removed 1 spent proof"}).waitFor();
    assert.equal(await old.page.locator("#balance").textContent(),"0");
    await old.context.close();
    console.log(JSON.stringify({cashu_send_fault:meltFault,cashu_token_sats:2,mint_input_fee:1,sender_change_sats:1,
        one_send_swap:acceptedSends,pending_backup_recovered:true,completed_handoff_restored:true,
        recipient_net_sats:1,used_handoff_not_shown:true,stale_proof_removed:true,failed_proof_check_held:true}));
}

(async () => {
    const browser = await chromium.launch({headless:true,args:["--disable-background-networking"]});
    try {
        const wrong = await contextFor(browser, Array(32).fill(28));
        const denied = await wrong.newPage();
        await denied.goto(walletOrigin);
        await denied.getByLabel("Wallet passphrase").fill(passphrase);
        await denied.getByRole("button",{name:"Create wallet"}).click();
        await denied.getByRole("status").filter({hasText:"configured NIP-07 owner"}).waitFor();
        assert(!(await denied.locator("#wallet").isVisible()));
        await wrong.close();

        const context = await contextFor(browser);
        const wallet = await context.newPage();
        await openWallet(wallet,false);
        const request = await wallet.locator("#request").inputValue();
        assert.match(request,/^CREQB/);
        await openWallet(wallet,true);
        assert.equal(await wallet.locator("#request").inputValue(),request);

        const cas = await context.newPage();
        await cas.goto(casOrigin+"/cas/setup");
        await cas.locator("#wallet-request").fill(request);
        await cas.getByRole("button",{name:"Preview wallet",exact:true}).click();
        await cas.locator("#fingerprint").waitFor();
        await cas.getByRole("button",{name:"Confirm and sign"}).click();
        await cas.getByRole("status").filter({hasText:"Address saved."}).waitFor();
        const alias = (await cas.locator("#saved-address").textContent()).split("@")[0];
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
        await cas.goto(casOrigin+"/cas/inbox");
        await cas.getByRole("button",{name:"Sign to view payments"}).click();
        await cas.getByText("Ecash issued",{exact:false}).waitFor();
        const exported = cas.waitForResponse(response=>new URL(response.url()).pathname==="/api/v1/inbox/export");
        await cas.getByRole("button",{name:"Export unspent ecash"}).click();
        assert.equal((await exported).status(),200);
        await cas.locator("#export-token").waitFor();
        const token = await cas.locator("#export-token").inputValue();
        assert.match(token,/^cashu[AB]/);
        assert.equal(signedExports,1);

        await paste(wallet,token);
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
        await page.getByLabel("Wallet passphrase").fill("incorrect passphrase");
        await page.getByLabel("Wallet backup file").setInputFiles(await backup.path());
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.getByRole("status").filter({hasText:"Backup could not be restored"}).waitFor();
        await page.getByLabel("Wallet passphrase").fill(passphrase);
        await page.getByLabel("Wallet backup file").setInputFiles(await backup.path());
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.getByRole("button",{name:"Check restored proofs"}).click();
        await page.waitForFunction(()=>document.querySelector("#balance").textContent==="14");
        await paste(page,token);
        await page.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor();
        assert.equal(swapRequests,expectedRequests);
        console.log(JSON.stringify({wrong_owner_denied:true,nip98_export:true,fault,
            accepted_swaps:acceptedSwaps,swap_requests:swapRequests,nut09_recoveries:restores,original_proofs_spent:spentOriginals,
            new_proofs_unspent:unspentOutputs,
            net_sats:14,parallel_duplicate_credit_sats:0,encrypted_backup_restored:true,wrong_backup_passphrase_denied:true}));
        if (meltFault) {
            await spendInBrowser(wallet,secondTab);
            await sendInBrowser(browser,context,wallet);
        }
    } finally { await browser.close(); }
})().catch(error => {
    console.error(error.message);
    console.error(error.stack?.split("\n").slice(1,4).join("\n"));
    process.exitCode = 1;
});
