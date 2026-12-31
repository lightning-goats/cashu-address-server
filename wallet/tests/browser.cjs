"use strict";

const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const assert = require("node:assert/strict");
const {createHash, randomBytes} = require("node:crypto");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);
const qrcode = require("../../web/vendor/qrcode.js");
const [root, edge, mintUpstream] = process.argv.slice(2);
const realDirectLookup = process.env.CAS_WALLET_TEST_DIRECT_REAL === "yes";
const realAutomaticInbox = process.env.CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL === "yes";
const canonicalFixture = realDirectLookup || realAutomaticInbox;
const walletOrigin = canonicalFixture ? "https://wallet.lightning-goats.com" : "https://wallet.fixture.test";
const casOrigin = canonicalFixture ? "https://lightning-goats.com" : "https://addresses.example.com";
const productionAssets = Boolean(process.env.CAS_WALLET_TEST_RELEASE_DIST);
const mintOrigin = productionAssets ? "https://mint.lightning-goats.com" : "https://mint.example.com";
const relay = productionAssets ? "wss://nos.lol/" : "wss://relay.example.com/";
const nostr = fs.readFileSync(process.env.CAS_NOSTR_BUNDLE, "utf8");
const currentAssets = process.env.CAS_WALLET_TEST_DIST;
const previousAssets = process.env.CAS_WALLET_TEST_PREVIOUS_DIST;
const upgradeAt = process.env.CAS_WALLET_TEST_UPGRADE_AT;
let assets = previousAssets || currentAssets;
const servedWallets = new Set();
if (previousAssets || upgradeAt) {
    assert(!productionAssets && previousAssets && ["import", "melt", "send"].includes(upgradeAt));
    assert(!fs.readFileSync(previousAssets + "/wallet.js").equals(fs.readFileSync(currentAssets + "/wallet.js")),
        "upgrade must exercise two different wallet builds");
}
function upgradeWhilePending(step) {
    if (step !== upgradeAt) return;
    assert.equal(assets, previousAssets);
    assert(servedWallets.has(previousAssets));
    assets = currentAssets;
}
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
const automatic = process.env.CAS_WALLET_TEST_AUTOMATIC === "yes";
const automaticInbox = process.env.CAS_WALLET_TEST_AUTOMATIC_INBOX === "yes";
const fallbackOperation = "474e7e3a-e408-4787-8f60-de17caef66c0";
let fallbackToken;
let automaticPolls = 0;
let automaticSessions = 0;
const deliveryFence = process.env.CAS_WALLET_TEST_DELIVERY_FENCE === "yes";
const direct = process.env.CAS_WALLET_TEST_DIRECT === "yes";
let directLookup;
let recipientSwaps = 0;
let fixedDirectReady = false;
const multipleAccounts = process.env.CAS_WALLET_TEST_ACCOUNTS === "yes";
const mobile = process.env.CAS_WALLET_TEST_MOBILE === "yes";
const cameraPayments = process.env.CAS_WALLET_TEST_CAMERA === "yes";
const screenshots = process.env.CAS_WALLET_TEST_SCREENSHOTS;
assert(["before", "after"].includes(fault));
const expectedRequests = fault === "after" ? 1 : 2;
const meltFault = process.env.CAS_WALLET_TEST_MELT_FAULT;
assert(!meltFault || ["before", "after"].includes(meltFault));
const expiryTest = process.env.CAS_WALLET_TEST_EXPIRY === "yes";
let expiryReply;
let expiryReads = 0;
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
let rejectSameMint = false;

const edgeRequest = (request) => new Promise((resolve, reject) => {
    const url = new URL(request.url());
    const fixed = realDirectLookup && fixedDirectReady &&
        (url.pathname.startsWith("/api/v1/account/") || url.pathname.startsWith("/api/v1/direct-cashu/"));
    const req = http.request({socketPath: fixed ? root + "/fixed-direct.sock" : edge, path: url.pathname + url.search,
        method: request.method(), headers: request.headers()}, response => {
        const chunks = [];
        response.on("data", chunk => chunks.push(chunk));
        response.on("end", () => resolve({status: response.statusCode, headers: response.headers, body: Buffer.concat(chunks)}));
    });
    req.on("error", reject);
    req.end(request.postDataBuffer() || undefined);
});

function mockAutomaticInbox(verifyEvent) {
    const challenges = new Set();
    const tokens = new Set();
    const prefix = "/api/v1/inbox/automatic/";
    return async (route, request, url) => {
        const headers = {"access-control-allow-origin":walletOrigin,"access-control-allow-methods":"POST, OPTIONS",
            "access-control-allow-headers":"content-type, authorization", "cache-control":"no-store"};
        if (request.method() === "OPTIONS") return route.fulfill({status:204,headers});
        assert.equal(request.method(),"POST");
        const body = request.postData() ?? "";
        const auth = request.headers().authorization;
        const path = url.pathname.slice(prefix.length);
        if (path === "challenge") {
            const challenge = randomBytes(32).toString("base64url");
            challenges.add(challenge);
            return route.fulfill({headers,json:{sign_url:casOrigin+prefix+"session?challenge="+challenge}});
        }
        if (path === "session") {
            assert(challenges.delete(url.searchParams.get("challenge")));
            assert.match(auth,/^Nostr /);
            const event = JSON.parse(Buffer.from(auth.slice(6),"base64").toString());
            assert(verifyEvent(event));
            assert.equal(event.kind,27235);
            const digest = createHash("sha256").update(body).digest("hex");
            assert.deepEqual(event.tags,[["u",url.href],["method","POST"],["payload",digest]]);
            assert.equal(body,"{}");
            const token = randomBytes(32).toString("base64url");
            tokens.add("Bearer "+token);
            automaticSessions++;
            return route.fulfill({headers,json:{token,expires_in:120}});
        }
        if (!tokens.has(auth)) return route.fulfill({headers,status:401,json:{}});
        if (path === "poll") {
            automaticPolls++;
            assert.equal(body,"{}");
            return route.fulfill({headers,json:{operations:fallbackToken ? [fallbackOperation] : [],next_before:null}});
        }
        assert.equal(path,"export");
        assert.equal(JSON.parse(body).operation,fallbackOperation);
        return route.fulfill({headers,json:{token:fallbackToken,sats:15}});
    };
}

async function contextFor(browser, key = ownerSecret, recipient = false) {
    const fallback = automaticInbox && !realAutomaticInbox
        ? mockAutomaticInbox((await import("nostr-tools/pure")).verifyEvent) : undefined;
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
            if (productionAssets && url.pathname === "/wallet-config.json") {
                return route.fulfill({json:{owner:process.env.CAS_WALLET_TEST_OWNER, relay, automaticInbox:true,
                    deliverySigner:process.env.CAS_WALLET_TEST_DELIVERY_SIGNER, directCashu:true}});
            }
            const files = {"/": ["index.html", "text/html"], "/wallet.js": ["wallet.js","text/javascript"],
                "/wallet.css":["wallet.css", "text/css"], "/wallet-icon-192.png":["wallet-icon-192.png", "image/png"]};
            const asset = files[url.pathname];
            if (url.pathname === "/wallet.js") servedWallets.add(assets);
            if (asset) return route.fulfill({contentType:asset[1],body:fs.readFileSync(assets+"/"+asset[0]),
                headers:{"content-security-policy":fs.readFileSync(assets+"/CONTENT-SECURITY-POLICY.txt","utf8").trim()}});
        }
        if (url.origin === casOrigin) {
            if (fallback && url.pathname.startsWith("/api/v1/inbox/automatic/")) return fallback(route,request,url);
            if (realAutomaticInbox && request.method() === "POST") {
                if (url.pathname === "/api/v1/inbox/automatic/session") automaticSessions++;
                if (url.pathname === "/api/v1/inbox/automatic/poll") {
                    automaticPolls++;
                    // Snapshot the original export privately for replay assertions before
                    // the automatic wallet can consume the fixture's proofs.
                    if (!fallbackToken) return route.fulfill({json:{operations:[],next_before:null},
                        headers:{"access-control-allow-origin":walletOrigin,"cache-control":"no-store"}});
                }
            }
            if (direct && !realDirectLookup && url.pathname === "/api/v1/direct-cashu/recipient") {
                assert.equal(request.method(), "GET");
                assert(!request.headers().authorization && !request.headers().cookie);
                return route.fulfill({headers:{"access-control-allow-origin":walletOrigin, "cache-control":"no-store"},
                    status:directLookup ? 200 : 404, json:directLookup ?? {}});
            }
            if (url.pathname === "/api/v1/inbox/export" && request.method() === "POST") {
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
            if (rejectSameMint && url.pathname === "/v1/melt/quote/bolt11") {
                return route.fulfill({status:400, headers:cors, json:{code:10000,
                    detail:"address quotes require an external Lightning payment"}});
            }
            const body = request.postDataBuffer();
            if (url.pathname === "/v1/checkstate" && failCheckstate) return route.abort("failed");
            if (url.pathname === "/v1/swap" && sendPhase && !recipient) {
                sendRequests++;
                if (sendRequests === 1) {
                    savedSend = body;
                    if (meltFault === "before") return route.abort("failed");
                } else {
                    assert(body.equals(savedSend), "retry changed the saved Cashu send");
                }
            } else if (url.pathname === "/v1/swap" && !recipient) {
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
            if (expiryReply) {
                if (/^\/v1\/melt\/quote\/bolt11\//.test(url.pathname)) {
                    expiryReads++;
                    const quote = JSON.parse(data);
                    const issuerTime = Date.parse(result.headers.get("x-fixture-origin-date")) / 1000;
                    assert(Number.isSafeInteger(issuerTime));
                    assert.equal(quote.state,"UNPAID");
                    cors["cache-control"] = expiryReply === "cacheable" ? "public" : "no-store";
                    if (expiryReply !== "unexposed") cors["access-control-expose-headers"] = "X-Cashu-Issuer-Time";
                    if (expiryReply !== "missing") {
                        cors["x-cashu-issuer-time"] = String(expiryReply === "early" ? quote.expiry : issuerTime);
                    }
                    if (expiryReply === "wrong-quote") quote.quote = "00000000-0000-0000-0000-000000000000";
                    if (expiryReply === "pending-quote") quote.state = "PENDING";
                    return route.fulfill({status:result.status,headers:cors,json:quote});
                }
                if (url.pathname === "/v1/checkstate" && ["partial","wrong-y","pending-input"].includes(expiryReply)) {
                    const reply = JSON.parse(data);
                    assert(reply.states.length > 0);
                    if (expiryReply === "partial") reply.states.pop();
                    if (expiryReply === "wrong-y") reply.states[0].Y = "02" + "00".repeat(32);
                    if (expiryReply === "pending-input") reply.states[0].state = "PENDING";
                    return route.fulfill({headers:cors,json:reply});
                }
                if (url.pathname === "/v1/restore" && expiryReply === "nonempty-restore") {
                    return route.fulfill({headers:cors,json:{outputs:[],signatures:[{}]}});
                }
            }
            if (url.pathname === "/v1/swap" && result.ok && sendPhase && !recipient) {
                acceptedSends++;
                if ((meltFault === "after" || direct) && acceptedSends === 1) return route.abort("failed");
            } else if (url.pathname === "/v1/swap" && result.ok && !recipient) {
                acceptedSwaps++;
                if (fault === "after" && acceptedSwaps === 1) return route.abort("failed");
            }
            if (url.pathname === "/v1/swap" && result.ok && recipient) recipientSwaps++;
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

async function interceptDelivery(context) {
    const {verifyEvent} = await import("nostr-tools/pure");
    const clients = new Map();
    await context.routeWebSocket(relay, route => {
        const challenge = randomBytes(24).toString("hex");
        let recipient;
        let authenticated = false;
        route.onMessage(message => {
            const [kind, id, filter] = JSON.parse(message);
            if (kind === "CLOSE") {
                clients.delete(route);
                return;
            }
            if (kind === "AUTH") {
                const event = id;
                assert.equal(verifyEvent(event), true);
                assert.equal(event.kind, 22242);
                assert.equal(event.pubkey, recipient);
                assert.deepEqual(event.tags, [["relay",relay],["challenge",challenge]]);
                assert.equal(event.content, "");
                authenticated = true;
                route.send(JSON.stringify(["OK","unrelated",true,""]));
                route.send(JSON.stringify(["OK",event.id,true,""]));
                return;
            }
            assert.equal(kind, "REQ");
            assert.deepEqual(filter.kinds, [1059]);
            assert.equal(filter["#p"].length, 1);
            if (!authenticated) {
                [recipient] = filter["#p"];
                route.send(JSON.stringify(["CLOSED",id,"auth-required: fixture"]));
                route.send(JSON.stringify(["AUTH",challenge]));
                return;
            }
            assert.equal(filter["#p"][0],recipient);
            clients.set(route, id);
            route.send(JSON.stringify(["EOSE", id]));
        });
        route.onClose(() => clients.delete(route));
    });
    return events => {
        assert(clients.size > 0, "Wallet did not subscribe to the fixture relay");
        for (const [route, id] of clients) {
            for (const event of events) route.send(JSON.stringify(["EVENT", id, event]));
        }
    };
}

function interceptDirectRelay() {
    const subscribers = new Map();
    const published = [];
    async function attach(context) {
        await context.routeWebSocket(relay, route => {
            route.onClose(() => subscribers.delete(route));
            route.onMessage(raw => {
                const [verb, ...fields] = JSON.parse(raw);
                if (verb === "REQ") {
                    const [id, filter] = fields;
                    subscribers.set(route, {id, key:filter["#p"][0]});
                    route.send(JSON.stringify(["EOSE", id]));
                    return;
                }
                assert.equal(verb, "EVENT");
                const [event] = fields;
                published.push(event);
                if (published.length === 1) {
                    route.close();
                    return;
                }
                route.send(JSON.stringify(["OK", event.id, true, ""]));
                for (const [socket, target] of subscribers) {
                    if (!event.tags.some(tag => tag[0] === "p" && tag[1] === target.key)) continue;
                    socket.send(JSON.stringify(["EVENT", target.id, event]));
                    socket.send(JSON.stringify(["EVENT", target.id, event]));
                }
            });
        });
    }
    return {published, attach};
}

async function fixtureGifts(request, token) {
    const {Mint, PaymentRequest, Wallet, getDecodedToken} = await import("@cashu/cashu-ts");
    const {decode} = await import("nostr-tools/nip19");
    const {wrapEvent} = await import("nostr-tools/nip59");
    const parsed = PaymentRequest.fromEncodedRequest(request);
    const recipient = decode(parsed.transport[0].target).data.pubkey;
    const fixtureMint = new Wallet(new Mint(mintUpstream.replace(/\/$/, "")));
    await fixtureMint.loadMint();
    const decoded = getDecodedToken(token, fixtureMint.keyChain.getKeysets().map(({id}) => id));
    const proofs = decoded.proofs.map(proof => ({...proof, amount: proof.amount.toNumber()}));
    const payload = {...decoded, proofs, id:parsed.id};
    const make = (key, body) => wrapEvent({
        kind:14, created_at:Math.floor(Date.now()/1000), tags:[["p",recipient]],
        content:JSON.stringify(body),
    }, new Uint8Array(32).fill(key), recipient);
    return {
        invalid:[make(34,payload), make(33,{...payload,id:"wrong request"})],
        first:make(33,payload),
        replay:make(33,payload),
    };
}

async function view(page, name) {
    const link = page.locator(`.wallet-nav a[href="#${name}"]`);
    if (await link.getAttribute("aria-current") !== "page") await link.click();
    await page.locator("#" + name).waitFor();
}
async function expand(page, selector) {
    const details = page.locator(selector);
    if (!(await details.evaluate(node => node.open))) await details.locator("summary").click();
}
async function openWallet(page, existing, destination = "receive") {
    await page.goto(walletOrigin);
    if (multipleAccounts) await page.getByRole("button",{name:"Use current signer account"}).click();
    await page.getByLabel("Wallet passphrase").fill(passphrase);
    await page.getByRole("button",{name:existing ? "Unlock wallet" : "Create wallet"}).click();
    await page.getByRole("region",{name:"Unlocked wallet"}).waitFor({timeout:7000})
        .catch(async () => { throw new Error("Wallet open failed: " + await page.locator("#status").textContent()); });
    await view(page,destination);
}
async function paste(page, token) {
    await view(page,"receive");
    await expand(page,"#manual-claim");
    await page.getByLabel("Cashu token",{exact:true}).fill(token);
    await page.getByRole("button",{name:"Import token"}).click();
}

async function screenshot(page, state) {
    assert(await page.evaluate(() => document.documentElement.scrollWidth === innerWidth), "Wallet page overflow");
    await page.locator(".app-header img").evaluate(icon => icon.decode());
    if (!screenshots) return;
    await page.screenshot({path:path.join(screenshots,`${mobile ? "mobile" : "desktop"}-${state}.png`),
        mask:[page.locator("#active-owner"),page.locator("#request"),page.locator("#token"),
            page.locator("#invoice"),page.locator("#address-status"),page.locator("#receive-qr")]});
}

async function qrImage(page, text) {
    const qr = qrcode(0, text.length > 2000 ? "L" : "M");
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

async function scanPayment(page, text) {
    await scanQrFrame(page, (await qrImage(page, text)).buffer);
}

async function qrCanvasPng(canvas) {
    const data = await canvas.evaluate(element => element.toDataURL("image/png").split(",")[1]);
    return Buffer.from(data, "base64");
}

async function scanQrFrame(page, image) {
    await page.evaluate(bytes => {
        Object.defineProperty(navigator.mediaDevices, "getUserMedia", {configurable:true, value:async options => {
            if (options.audio || options.video.facingMode.ideal !== "environment") throw new Error("Unexpected camera request");
            const image = await createImageBitmap(new Blob([Uint8Array.from(bytes)],{type:"image/png"}));
            const canvas = document.createElement("canvas");
            canvas.width = image.width;
            canvas.height = image.height;
            const stream = canvas.captureStream(10);
            const [track] = stream.getVideoTracks();
            window.fixtureCamera = track;
            const paint = () => canvas.getContext("2d").drawImage(image, 0, 0);
            paint();
            const timer = setInterval(() => {
                if (track.readyState === "ended") {
                    clearInterval(timer);
                    image.close();
                }
                else paint();
            }, 80);
            return stream;
        }});
    }, [...image]);
    await page.getByRole("button", {name:"Scan QR",exact:true}).click();
    await page.waitForFunction(() => window.fixtureCamera?.readyState === "ended" && !document.querySelector("#scan-dialog").open,
        {}, {timeout:8000}).catch(async () => {
        throw new Error("Camera did not finish: " + await page.locator("#scan-status").textContent());
    });
}
async function waitForFile(name) {
    for (let i=0; !fs.existsSync(root+"/"+name); i++) {
        if (i>450) throw new Error("Fixture milestone not available: "+name);
        await new Promise(resolve=>setTimeout(resolve,100));
    }
}

async function spendInBrowser(wallet, secondTab) {
    await view(wallet,"send");
    await expand(wallet,"#invoice-options");
    const invoice = fs.readFileSync(root+"/spend-invoice", "utf8");
    const lookup = async () => {
        await wallet.getByLabel("Lightning Address",{exact:true}).fill("sat@tip.example.com");
        await wallet.getByLabel("Lightning Address amount (sats)",{exact:true}).fill("8");
        await wallet.getByRole("button",{name:"Review Lightning payment"}).click();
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
        rejectSameMint = true;
        await lookup();
        await wallet.getByRole("status").filter({hasText:"This address needs a payment from a different Lightning wallet."}).waitFor();
        assert.equal(await wallet.locator("#balance").textContent(), "14");
        assert.equal(meltRequests, 0);
        rejectSameMint = false;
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
    await wallet.getByLabel("Read invoice from a QR image").setInputFiles(await qrImage(wallet,invoice));
    await wallet.getByRole("status").filter({hasText:"QR read"}).waitFor();
    assert.equal(await wallet.getByLabel("BOLT11 invoice").inputValue(),invoice);
    assert.equal(meltRequests,0,"QR scan attempted to pay");
    if (cameraPayments) {
        await scanPayment(wallet, "lightning:" + invoice.toUpperCase());
        await wallet.getByRole("button", {name:"Confirm payment"}).waitFor();
        console.log("Camera detected a BOLT11 invoice and opened the Lightning review without paying.");
    } else await review();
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
    upgradeWhilePending("melt");
    await openWallet(wallet,true,"send");
    await openWallet(secondTab,true,"send");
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
    await openWallet(wallet,true,"send");
    await expand(wallet,"#invoice-options");
    assert.equal(await wallet.locator("#balance").textContent(),"4");
    assert.match(await wallet.locator("#activity-list li").first().textContent(),/Sent 8 sats.*Lightning · 2 sats fee/);
    assert.equal(await wallet.locator("#activity-list time").count(),2);
    await wallet.getByLabel("BOLT11 invoice").fill(invoice);
    await wallet.getByRole("button",{name:"Review payment"}).click();
    await wallet.getByRole("status").filter({hasText:"already paid by this wallet"}).waitFor();
    assert.equal(meltQuotes,2,"duplicate invoice reached the mint");
    console.log(JSON.stringify({melt_fault:meltFault,invoice_sats:8,maximum_lightning_fee:4,mint_input_fee:1,
        change_sats:4,recovery_survives_reload:true,one_accepted_melt:acceptedMelts,byte_identical_retry:meltFault==="before",
        repeated_invoice_denied:true,incomplete_change_held:true,lnurl_checks:meltFault==="after"}));
}

async function downloadBackup(page) {
    await view(page,"settings");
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
    if (multipleAccounts) await page.getByRole("button",{name:"Use current signer account"}).click();
    await page.getByLabel("Wallet passphrase").fill(passphrase);
    await page.getByLabel("Wallet backup file").setInputFiles(path);
    await page.getByRole("button",{name:"Restore backup"}).click();
    await page.getByText("Backup restored. Resolve any pending operation").waitFor();
    assert.equal(await page.locator("#balance").textContent(),"0");
    return {context,page};
}

async function releaseInBrowser(wallet) {
    await view(wallet,"send");
    await expand(wallet,"#invoice-options");
    await wallet.getByLabel("BOLT11 invoice").fill(fs.readFileSync(root+"/spend-invoice","utf8"));
    await wallet.getByRole("button",{name:"Review payment"}).click();
    await wallet.getByRole("button",{name:"Confirm payment"}).click();
    await wallet.getByRole("status").filter({hasText:"Lightning payment pending"}).waitFor();
    assert.equal(meltRequests,1);
    assert.equal(acceptedMelts,0);
    assert.equal(await wallet.locator("#balance").textContent(),"0");
    const saved = fs.readFileSync(await downloadBackup(wallet));
    await view(wallet,"send");
    const selectRelease = () => wallet.getByText("Release proofs from an expired unpaid payment",{exact:true}).click();
    const release = () => wallet.getByRole("button",{name:"Verify expiry and release proofs"}).click();
    await selectRelease();
    expiryReply = "missing";
    await release();
    await wallet.getByRole("status").filter({hasText:"Confirm all other wallet copies"}).waitFor();
    assert.equal(expiryReads,0);
    await selectRelease();

    const {quote} = JSON.parse(firstMelt);
    // The page is deliberately wrong about time. Wait for expiry according to
    // Date from exact 7994 on its loopback quote route, never the page clock.
    await wallet.clock.setFixedTime(new Date(Date.now()+86400000));
    const url = new URL("/v1/melt/quote/bolt11/"+quote,mintUpstream);
    const deadline = Date.now()+22000;
    for (;;) {
        const response = await fetch(url);
        const status = await response.json();
        assert.equal(status.state,"UNPAID");
        const issuerTime = Date.parse(response.headers.get("x-fixture-origin-date")) / 1000;
        assert(Number.isSafeInteger(issuerTime) && status.expiry - issuerTime <= 15, "Fixture quote TTL or issuer clock is wrong");
        if (issuerTime > status.expiry) break;
        assert(Date.now()<deadline, "Issuer did not observe expiry within the fixture window");
        await new Promise(resolve=>setTimeout(resolve,250));
    }
    for (const mode of ["missing","unexposed","early","cacheable","wrong-quote","pending-quote",
        "partial","wrong-y","pending-input","nonempty-restore"]) {
        expiryReply = mode;
        await selectRelease();
        await wallet.getByLabel("I stopped payment retries").check();
        await release();
        await wallet.getByRole("status").filter({hasText:"Proofs remain reserved"}).waitFor();
        assert.equal(await wallet.locator("#balance").textContent(),"0");
        assert(saved.equals(fs.readFileSync(await downloadBackup(wallet))), "Vault changed during " + mode);
        await view(wallet,"send");
    }
    expiryReply = "valid";
    await selectRelease();
    await wallet.getByLabel("I stopped payment retries").check();
    await release();
    await wallet.getByRole("status").filter({hasText:"Expired payment cleared"}).waitFor();
    assert.equal(await wallet.locator("#balance").textContent(),"14");
    await openWallet(wallet,true);
    assert.equal(await wallet.locator("#balance").textContent(),"14");
    assert(await wallet.getByRole("button",{name:"Check pending payment"}).isHidden());
    assert.equal(meltRequests,1);
    assert.equal(meltQuotes,1);
    console.log(JSON.stringify({expired_unpaid_release:true,unsigned_time_or_failed_checks_held:10,
        quiescence_required:true,vault_bytes_unchanged_on_denial:true,balance_after_reload:14,
        accepted_melts:acceptedMelts,replacement_quotes:0}));
}

async function sendInBrowser(browser, context, wallet) {
    const stale = await downloadBackup(wallet);
    sendPhase = true;
    await view(wallet,"send");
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
    upgradeWhilePending("send");
    await context.close(); // Fence the old profile before using its copy.
    const pending = await restoreBackup(browser,pendingBackup);
    let page = pending.page;
    await view(page,"send");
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
    await page.getByLabel("Bearer Cashu token", {exact:true}).waitFor();
    const token = await page.getByLabel("Bearer Cashu token", {exact:true}).inputValue();
    assert.match(token,/^cashuB/);
    const completed = await downloadBackup(page);
    await pending.context.close();
    const restored = await restoreBackup(browser,completed);
    page = restored.page;
    await view(page,"send");
    await page.getByRole("button",{name:"Check restored proofs"}).click();
    await page.waitForFunction(()=>document.querySelector("#balance").textContent==="1");
    await page.getByRole("button",{name:"Show saved token"}).click();
    await page.getByLabel("Bearer Cashu token", {exact:true}).waitFor();
    assert.equal(await page.getByLabel("Bearer Cashu token", {exact:true}).inputValue(),token);
    const recipient = await contextFor(browser, multipleAccounts ? Array(32).fill(28) : ownerSecret, true);
    const receiver = await recipient.newPage();
    await openWallet(receiver,false);
    if (cameraPayments) {
        await page.getByRole("button",{name:"Show Cashu QR"}).click();
        const qr = await qrCanvasPng(page.getByRole("img",{name:"Bearer Cashu token QR"}));
        await scanQrFrame(receiver, qr);
        assert.equal(await receiver.getByLabel("Cashu token",{exact:true}).inputValue(),token);
        console.log("Camera detected the sending wallet’s bearer QR and opened Cashu import.");
    } else {
        await expand(receiver,"#manual-claim");
        await receiver.getByLabel("Read token from a QR image").setInputFiles(await qrImage(receiver,token));
        await receiver.getByRole("status").filter({hasText:"QR read"}).waitFor();
    }
    assert.equal(await receiver.locator("#balance").textContent(),"0");
    await receiver.getByRole("button",{name:"Import token"}).click();
    await receiver.getByRole("status").filter({hasText:"Credited 1 sats"}).waitFor();
    assert.equal(await receiver.locator("#balance").textContent(),"1");
    await paste(receiver,token);
    await receiver.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor();
    await recipient.close();
    await page.getByRole("button",{name:"Show saved token"}).click();
    await page.getByRole("status").filter({hasText:"could not be confirmed unspent"}).waitFor();
    assert(await page.getByLabel("Bearer Cashu token", {exact:true}).isHidden());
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

async function directInBrowser(browser, relay, sender) {
    const receiverContext = await contextFor(browser, Array(32).fill(28), true);
    const {published:events} = relay;
    await relay.attach(receiverContext);
    const receiver = await receiverContext.newPage();
    await openWallet(receiver, false);
    await receiver.getByText("Automatic claiming is connected.").waitFor();
    let address;
    let request;
    if (realDirectLookup) {
        fs.closeSync(fs.openSync(root+"/fixed-direct-requested","wx",0o600));
        await waitForFile("fixed-direct-ready");
        fixedDirectReady = true;
        await receiver.getByRole("button",{name:"Load Lightning address"}).click();
        await receiver.locator("#wallet-fingerprint").waitFor();
        await receiver.getByRole("button",{name:"Confirm and sign"}).click();
        await receiver.getByText("Lightning address ready.").waitFor();
        address = await receiver.locator("#address-status").textContent();
        await expand(receiver, "#direct-consent");
    } else {
        const encoded = await receiver.locator("#request").inputValue();
        // Mirror the CAS conversion to creqA using the original CREQB lock.
        const {bech32m} = await import("@scure/base");
        const {PaymentRequest} = await import("@cashu/cashu-ts");
        const bytes = bech32m.fromWords(bech32m.decode(encoded,8192).words);
        const fields = new Map();
        for (let offset = 0; offset < bytes.length;) {
            const size = (bytes[offset+1] << 8) + bytes[offset+2];
            fields.set(bytes[offset], bytes.slice(offset+3,offset+3+size));
            offset += size + 3;
        }
        const lock = fields.get(8);
        assert.deepEqual([...lock.subarray(0,7)],[1,0,1,0,2,0,66]);
        const parsed = PaymentRequest.fromEncodedRequest(encoded);
        parsed.nut10 = {kind:"P2PK",data:new TextDecoder().decode(lock.subarray(7))};
        request = parsed.toEncodedCreqA().replace(/=+$/, "");
        address = "recipient@addresses.example.com";
    }
    await view(sender, "send");
    const review = async (amount = "2") => {
        await sender.getByLabel("Lightning Address",{exact:true}).fill(address);
        await sender.getByLabel("Lightning Address amount (sats)").fill(amount);
        await sender.getByRole("button",{name:"Review payment", exact:true}).first().click();
    };
    const enable = async () => {
        if (realDirectLookup) {
            await receiver.getByRole("button",{name:"Allow direct Cashu and sign"}).click();
            await receiver.getByText("Direct Cashu payments are allowed for this address.").waitFor();
        } else directLookup = {address,direct_request:request};
    };
    const disable = async () => {
        if (realDirectLookup) {
            await receiver.getByRole("button",{name:"Disable direct Cashu and sign"}).click();
            await receiver.getByText("Direct Cashu payments are disabled for this address.").waitFor();
        } else directLookup = undefined;
    };
    if (!realDirectLookup) {
        directLookup = {address:"changed@addresses.example.com",direct_request:request};
        await review();
        await sender.getByText("The direct Cashu lookup returned a different address.").waitFor();
    } else {
        const status = await sender.evaluate(async url => (await fetch(url, {credentials:"omit"})).status,
            casOrigin + "/api/v1/direct-cashu/" + address.split("@")[0]);
        assert.equal(status, 404);
    }
    await enable();
    await review();
    await sender.getByRole("button",{name:"Confirm Cashu transfer"}).waitFor();
    await disable();
    await sender.getByRole("button",{name:"Confirm Cashu transfer"}).click();
    await sender.getByText("This address changed its receiving details.").waitFor();
    assert.equal(sendRequests + meltRequests, 0);

    sendPhase = true;
    await enable();
    await review("1");
    await sender.getByText("Increase the amount so the recipient receives at least 1 sat").waitFor();
    assert.equal(sendRequests + meltRequests, 0);
    if (cameraPayments) {
        await scanPayment(sender, await receiver.locator("#request").inputValue());
        await sender.getByLabel("Cashu amount (sats)", {exact:true}).fill("2");
        await sender.getByRole("button", {name:"Review Cashu transfer",exact:true}).click();
        console.log("Camera detected the receiving wallet’s locked Cashu request and opened the transfer review.");
    } else await review();
    await sender.getByRole("button",{name:"Confirm Cashu transfer"}).waitFor();
    assert.equal(await sender.locator("#direct-total").textContent(), "3");
    assert.equal(await sender.locator("#direct-net").textContent(), "1");
    await sender.getByRole("button",{name:"Confirm Cashu transfer"}).click();
    await sender.getByText("Cashu send pending.").waitFor();
    assert.equal(acceptedSends, 1);
    assert.equal(events.length, 0);
    await openWallet(sender, true, "send");
    await sender.getByRole("button",{name:"Check pending send"}).click();
    await sender.getByText("Cashu transfer saved. Retry delivery").waitFor();
    assert.equal(events.length, 1);
    await openWallet(sender, true, "send");
    await sender.getByRole("button",{name:"Retry delivery"}).click();
    await sender.getByText("Cashu transfer sent.").waitFor();
    await receiver.getByText("Automatically credited 1 sats.").waitFor();
    assert.equal(await sender.locator("#balance").textContent(), "11");
    assert.equal(await receiver.locator("#balance").textContent(), "1");
    assert.equal(acceptedSends, 1);
    assert.equal(recipientSwaps, 1);
    assert.equal(meltQuotes + meltRequests, 0);
    assert.equal(events.length, 2);
    assert.deepEqual(events[0], events[1]);
    assert.match(await receiver.locator("#activity-list li").textContent(), /Received 1 sats.*Cashu/);
    await receiverContext.close();
    console.log(JSON.stringify({sameMintDirect:true,senderSats:11,recipientSats:1,
        senderSwaps:acceptedSends,recipientSwaps,unchangedGiftRetry:true,lightningMeltRequests:meltRequests,realDirectLookup}));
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
        const directRelay = direct ? interceptDirectRelay() : undefined;
        if (directRelay) await directRelay.attach(context);
        const sendGift = automatic || productionAssets ? await interceptDelivery(context) : undefined;
        const wallet = await context.newPage();
        await openWallet(wallet,false,"home");
        await screenshot(wallet,"home");
        await wallet.getByRole("link",{name:"Receive to wallet"}).click();
        await wallet.locator("#receive").waitFor();
        await screenshot(wallet,"receive");
        await expand(wallet,"#cashu-request");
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
            await wallet.locator("#wallet-fingerprint").waitFor({timeout:7000})
                .catch(async () => { throw new Error("Address preview failed: " + await wallet.locator("#status").textContent()); });
            assert.match(await wallet.locator("#wallet-fingerprint").textContent(),/^[0-9a-f]{16}$/);
            await wallet.getByRole("button",{name:"Confirm and sign"}).click();
            await wallet.getByRole("status").filter({hasText:"Lightning address ready."}).waitFor();
            alias = (await wallet.locator("#address-status").textContent()).split("@")[0];
            if (cameraPayments) {
                const address = alias + "@" + new URL(casOrigin).hostname;
                await wallet.getByRole("button",{name:"Show Lightning QR"}).click();
                await scanQrFrame(wallet, await qrCanvasPng(wallet.getByRole("img",{name:"Lightning Address QR"})));
                assert.equal(await wallet.getByLabel("Lightning Address",{exact:true}).inputValue(),address);
                await wallet.evaluate(() => Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
                    configurable:true, value:async () => { throw new DOMException("Denied", "NotAllowedError"); },
                }));
                await wallet.getByRole("button",{name:"Scan QR",exact:true}).click();
                await wallet.getByText("Camera unavailable.",{exact:false}).waitFor();
                await wallet.getByLabel("Or paste payment details").fill("lightning:" + address);
                await wallet.getByRole("button",{name:"Continue",exact:true}).click();
                assert.equal(await wallet.getByLabel("Lightning Address",{exact:true}).inputValue(),address);
                assert.equal(meltRequests,0);
                console.log("Lightning Address QR routed to amount entry. Paste worked after camera permission denial.");
            }
            await cas.goto(casOrigin+"/cas");
            await openWallet(wallet,true);
            await wallet.getByRole("button",{name:"Load Lightning address"}).click();
            await wallet.getByText(alias + "@" + new URL(casOrigin).hostname,{exact:true}).waitFor();
        } else {
            await cas.goto(casOrigin+"/cas/setup");
            await cas.getByRole("button",{name:"Preview wallet",exact:true}).click();
            await cas.locator("#wallet-request-error").waitFor();
            assert.equal(await cas.locator("#wallet-request").getAttribute("aria-invalid"),"true");
            assert.equal(await cas.evaluate(() => document.activeElement.id),"wallet-request");
            if (screenshots) await cas.screenshot({path:path.join(screenshots,`${mobile ? "mobile" : "desktop"}-cas-setup-error.png`)});
            await cas.locator("#wallet-request").fill(request);
            await cas.getByRole("button",{name:"Preview wallet",exact:true}).click();
            await cas.locator("#fingerprint").waitFor();
            assert.equal(await cas.locator("#review-account").textContent(),process.env.CAS_WALLET_TEST_OWNER);
            assert.equal(await cas.locator("#review-address").textContent(),"Assigned when you sign");
            assert.equal(await cas.locator("#review-sharing").textContent(),"Sharing off");
            assert.equal(await cas.evaluate(() => document.activeElement.id),"route-review-heading");
            assert(await cas.evaluate(() => document.documentElement.scrollWidth === innerWidth));
            if (screenshots) await cas.screenshot({path:path.join(screenshots,`${mobile ? "mobile" : "desktop"}-cas-setup-review.png`),
                mask:[cas.locator("#wallet-request"),cas.locator("#review-account"),cas.locator("#fingerprint-value")],
                maskColor:"#565660"});
            await cas.getByLabel("Publish a payment page").check();
            await cas.getByLabel("Include my direct Cashu request",{exact:false}).check();
            assert.equal(await cas.locator("#review-sharing").textContent(),"Payment page, Direct Cashu request");
            await cas.getByLabel("Publish a payment page").uncheck();
            assert.equal(await cas.locator("#review-sharing").textContent(),"Sharing off");
            assert(await cas.locator("#direct-request").isDisabled());
            await cas.evaluate(() => window.fixtureSelectOwner(Array(32).fill(28)));
            await cas.getByRole("button",{name:"Confirm and sign"}).click();
            await cas.getByText("Your signer changed accounts.",{exact:false}).waitFor();
            await cas.evaluate(bytes => window.fixtureSelectOwner(bytes),ownerSecret);
            await cas.getByRole("button",{name:"Confirm and sign"}).click();
            await cas.getByRole("status").filter({hasText:"Address saved."}).waitFor();
            alias = (await cas.locator("#saved-address").textContent()).split("@")[0];
        }
        const invoice = await (integratedReceive ? wallet : cas).evaluate(async ({alias,casOrigin}) => {
            const options = {credentials:"omit", redirect:"error"};
            const discovery = await fetch(casOrigin+"/.well-known/lnurlp/"+encodeURIComponent(alias),options).then(response=>response.json());
            if (discovery.tag !== "payRequest") throw new Error("LNURL discovery failed");
            const callback = new URL(discovery.callback);
            if (callback.origin !== casOrigin) throw new Error("Unexpected callback origin");
            callback.searchParams.set("amount","15000");
            const reply = await fetch(callback,options);
            const payment = await reply.json();
            if (!reply.ok || typeof payment.pr !== "string") {
                throw new Error("CAS fixture callback returned " + reply.status + (payment.status === "ERROR" ? " (LNURL error)" : ""));
            }
            return payment.pr;
        },{alias,casOrigin});
        assert.match(invoice,/^lnbc/);
        fs.closeSync(fs.openSync(root+"/invoice-ready","wx",0o600));
        await waitForFile("issuance-ready");
        let token;
        let gifts;
        if (integratedReceive && !automatic && !automaticInbox) {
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
            if (automatic) {
                gifts = await fixtureGifts(request,token);
                await wallet.getByText("Automatic claiming is connected.").waitFor();
                sendGift(gifts.invalid);
                assert.equal(swapRequests,0);
                if (deliveryFence) {
                    fs.closeSync(fs.openSync(root+"/fence-exported","wx",0o600));
                    await waitForFile("fenced-gift-ready");
                    const emitted = JSON.parse(fs.readFileSync(root+"/fenced-gift.json", "utf8"));
                    gifts.first = emitted;
                    sendGift([emitted,emitted]);
                } else sendGift([gifts.first,gifts.first]);
            } else if (automaticInbox) {
                if (productionAssets) await wallet.getByText("Automatic claiming is connected.").waitFor();
                fallbackToken = token;
            } else {
                await paste(wallet,token);
            }
        }
        assert.match(token,/^cashu[AB]/);
        assert.equal(signedExports,1);

        await wallet.getByRole("status").filter({hasText:"Import pending"}).waitFor({timeout:automaticInbox ? 16000 : 8000})
            .catch(async()=>{throw new Error("Import step failed: "+await wallet.locator("#status").textContent());});
        assert.equal(acceptedSwaps,fault === "after" ? 1 : 0);
        upgradeWhilePending("import");
        assert.equal(await wallet.locator("#balance").textContent(),"0");
        await openWallet(wallet,true);
        const secondTab = await context.newPage();
        if (automatic) {
            await wallet.waitForFunction(()=>document.querySelector("#balance").textContent==="14");
            await openWallet(secondTab,true);
            await secondTab.getByText("Automatic claiming is connected.").waitFor();
            sendGift([gifts.first,gifts.replay]);
            assert.equal(await wallet.locator("#activity-list li").count(),1);
        } else if (automaticInbox) {
            assert(automaticPolls > 0 && automaticSessions > 0);
            await wallet.waitForFunction(()=>document.querySelector("#balance").textContent==="14");
            await openWallet(secondTab,true);
        } else {
            await openWallet(secondTab,true);
            await Promise.all([wallet,secondTab].map(page=>page.getByRole("button",{name:"Recover pending import"}).click()));
        }
        await Promise.all([wallet,secondTab].map(page=>page.waitForFunction(()=>document.querySelector("#balance").textContent==="14")));
        assert(spentOriginals && unspentOutputs && restores === (fault === "after" ? 1 : 0));
        assert.equal(acceptedSwaps,1);
        assert.equal(swapRequests,expectedRequests);

        await Promise.all([wallet,secondTab].map(page=>paste(page,token)));
        await Promise.all([wallet,secondTab].map(page=>page.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor()));
        assert.equal(swapRequests,expectedRequests);
        const backup = await downloadBackup(wallet);
        const encrypted = fs.readFileSync(backup);
        assert(!encrypted.includes(Buffer.from(token)));
        const restored = await contextFor(browser);
        if (directRelay) await directRelay.attach(restored);
        const page = await restored.newPage();
        await page.goto(walletOrigin);
        if (multipleAccounts) await page.getByRole("button",{name:"Use current signer account"}).click();
        await page.getByLabel("Wallet passphrase").fill("incorrect passphrase");
        await page.getByLabel("Wallet backup file").setInputFiles(backup);
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.getByRole("status").filter({hasText:"Backup could not be restored"}).waitFor();
        await screenshot(page,"restore-refused");
        await page.getByLabel("Wallet passphrase").fill(passphrase);
        await page.getByLabel("Wallet backup file").setInputFiles(backup);
        await page.getByRole("button",{name:"Restore backup"}).click();
        await page.getByRole("button",{name:"Check restored proofs"}).click();
        await page.waitForFunction(()=>document.querySelector("#balance").textContent==="14");
        assert.equal(await page.locator("#activity-list li").count(),1);
        assert.match(await page.locator("#activity-list li").textContent(),/Received 14 sats/);
        await paste(page,token);
        await page.getByRole("status").filter({hasText:"Added 0 sats"}).waitFor();
        assert.equal(swapRequests,expectedRequests);
        if (multipleAccounts) {
            await view(wallet,"settings");
            await wallet.evaluate(() => window.fixtureSelectOwner(Array(32).fill(28)));
            await wallet.getByRole("button",{name:"Use current signer account"}).click();
            await wallet.getByLabel("Wallet passphrase").fill(passphrase);
            await wallet.getByLabel("Wallet backup file").setInputFiles(backup);
            await wallet.getByRole("button",{name:"Restore backup"}).click();
            await wallet.getByRole("status").filter({hasText:"Backup could not be restored"}).waitFor();
            await wallet.getByLabel("Wallet passphrase").fill(passphrase);
            await wallet.getByRole("button",{name:"Create wallet"}).click();
            await wallet.getByRole("region",{name:"Unlocked wallet"}).waitFor();
            assert.equal(await wallet.locator("#balance").textContent(),"0");
            assert.equal(await wallet.locator("#activity-list li").count(),0);
            assert.notEqual(await wallet.locator("#request").inputValue(),request);
            await view(wallet,"settings");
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
            net_sats:14,parallel_duplicate_credit_sats:0,encrypted_backup_restored:true,wrong_backup_passphrase_denied:true,
            actual_fenced_gift_auto_claimed:deliveryFence && automatic}));
        if (automaticInbox) {
            await secondTab.close();
            await restored.close();
            await view(wallet,"settings");
            await wallet.getByRole("button",{name:"Lock wallet"}).click();
            await wallet.getByText("Wallet locked.").waitFor();
            const countAtLock = automaticPolls;
            await new Promise(resolve=>setTimeout(resolve,11500));
            assert.equal(automaticPolls,countAtLock);
            console.log("Signed inbox polled without another Nostr signature, recovered, preserved replay protection and stopped at lock.");
        }
        if (expiryTest) {
            await restored.close();
            await secondTab.close();
            await cas.close();
            await releaseInBrowser(wallet);
        } else if (direct) {
            await directInBrowser(browser, directRelay, wallet);
        } else if (meltFault) {
            await spendInBrowser(wallet,secondTab);
            await sendInBrowser(browser,context,wallet);
        }
        if (upgradeAt) {
            assert.equal(assets, currentAssets);
            assert(servedWallets.has(currentAssets));
            console.log("Recovered a pending " + upgradeAt + " across wallet builds.");
        }
    } finally { await browser.close(); }
})().catch(error => {
    console.error(error.message ?? (typeof error === "string" && error.startsWith("code length overflow")
        ? error : "Unexpected browser fixture error"));
    console.error(error.stack?.split("\n").slice(1,4).join("\n"));
    process.exitCode = 1;
});
