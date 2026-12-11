"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const {randomBytes, createHash} = require("node:crypto");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);
const origin = process.env.CAS_ORIGIN;
const request = fs.readFileSync(process.argv[2], "utf8").trim();

(async () => {
    const browser = await chromium.launch({headless: true});
    try {
        const context = await browser.newContext({ignoreHTTPSErrors: true, viewport: {width: 390, height: 844}});
        const privateKey = randomBytes(32).toString("hex");
        const bundle = fs.readFileSync(process.env.CAS_NOSTR_BUNDLE, "utf8");
        await context.addInitScript({
            content: bundle + `
                const fixtureKey = Uint8Array.from(${JSON.stringify([...Buffer.from(privateKey, "hex")])});
                window.nostr = {
                    signEvent: async (event) => NostrTools.finalizeEvent(event, fixtureKey),
                    getPublicKey: async () => NostrTools.getPublicKey(fixtureKey),
                };
                const recoveryKey = NostrTools.generateSecretKey();
                window.fixtureRecoverySigner = async (event) => NostrTools.finalizeEvent(event, recoveryKey);`,
        });
        const page = await context.newPage();
        const pageErrors = [];
        page.on("pageerror", (error) => pageErrors.push(error.message));

        if (process.env.CAS_BROWSER_LANDING_ORIGIN) {
            const landing = await context.newPage();
            await landing.goto(process.env.CAS_BROWSER_LANDING_ORIGIN);
            await landing.getByRole("heading", {name:"Receive sats at your Lightning address"}).waitFor();
            await landing.getByText("Address setup and your signed inbox open on", {exact:false}).waitFor();
            assert.equal(await landing.getByRole("link", {name:"Set up my address"}).getAttribute("href"), origin + "/cas/setup");
            assert.equal(await landing.getByRole("link", {name:"Open payment inbox"}).getAttribute("href"), origin + "/cas/inbox");
            assert.equal((await context.request.post(process.env.CAS_BROWSER_LANDING_ORIGIN + "/api/v1/account/challenge")).status(),404);
            await landing.close();
        }

        const walletOrigin = process.env.CAS_WALLET_API_ORIGIN;
        if (walletOrigin && process.env.CAS_TEST_OTHER_ORIGIN) {
            const crossOrigin = await context.newPage();
            const otherOrigin = process.env.CAS_TEST_OTHER_ORIGIN;
            crossOrigin.on("requestfailed", (request) => {
                const url = new URL(request.url());
                if (request.method() !== "POST" || url.pathname === "/api/v1/account/challenge") {
                    console.log("Fixture browser network result:", request.method(), url.pathname, request.failure().errorText);
                }
            });
            const post = (path, body, authorization) => crossOrigin.evaluate(async ({url, body, authorization}) => {
                const headers = {"Content-Type": "application/json"};
                if (authorization) headers.Authorization = authorization;
                const response = await fetch(url, {
                    method: "POST",
                    credentials: "omit",
                    redirect: "error",
                    headers,
                    body: JSON.stringify(body),
                });
                return {status: response.status, data: await response.json()};
            }, {url: origin + path, body, authorization});
            await crossOrigin.goto(walletOrigin);
            const preflight = await context.request.fetch(origin + "/api/v1/account/challenge", {
                method: "OPTIONS",
                headers: {"Origin": walletOrigin, "Access-Control-Request-Method": "POST",
                    "Access-Control-Request-Headers": "authorization,content-type"},
            });
            assert.equal(preflight.status(), 200);
            assert.equal(preflight.headers()["access-control-allow-origin"], walletOrigin);
            const challenge = await post("/api/v1/account/challenge", {});
            assert.equal(challenge.status, 200);
            assert.equal(new URL(challenge.data.sign_url).origin, origin);
            const inboxChallenge = await post("/api/v1/inbox/challenge", {action: "list"});
            assert.equal(inboxChallenge.status, 200);
            const inboxUrl = new URL(inboxChallenge.data.sign_url);
            const unsigned = await post(inboxUrl.pathname + inboxUrl.search, {});
            assert.equal(unsigned.status, 401);
            const event = await crossOrigin.evaluate(async (tags) => window.nostr.signEvent({
                kind: 27235, created_at: Math.floor(Date.now() / 1000), content: "", tags,
            }), [["u", inboxUrl.href], ["method", "POST"], ["payload", createHash("sha256").update("{}").digest("hex")]]);
            const authorization = "Nostr " + Buffer.from(JSON.stringify(event)).toString("base64");
            const signed = await post(inboxUrl.pathname + inboxUrl.search, {}, authorization);
            assert.equal(signed.status, 200);
            assert.deepEqual(signed.data.payments, []);
            assert.equal((await post(inboxUrl.pathname + inboxUrl.search, {}, authorization)).status, 401);
            await assert.rejects(post("/api/v1/inbox/retry", {}), /Failed to fetch/);
            await crossOrigin.goto(otherOrigin);
            await assert.rejects(post("/api/v1/account/challenge", {}), /Failed to fetch/);
            await crossOrigin.close();
        }

        const initial = await page.goto(origin + "/cas/setup");
        assert.ok(initial.headers()["content-security-policy"].includes("form-action 'none'"));
        await page.getByRole("button", {name: "Load existing settings"}).click();
        await page.getByRole("status").filter({hasText: "No address yet"}).waitFor();

        const png = await page.evaluate((value) => {
            const qr = window.qrcode(0, "M");
            qr.addData(value);
            qr.make();
            const size = qr.getModuleCount();
            const canvas = document.createElement("canvas");
            canvas.width = canvas.height = (size + 8) * 5;
            const ctx = canvas.getContext("2d");
            ctx.fillStyle = "#fff";
            ctx.fillRect(0, 0, canvas.width, canvas.height);
            ctx.fillStyle = "#000";
            for (let row = 0; row < size; row++) {
                for (let column = 0; column < size; column++) {
                    if (qr.isDark(row, column)) ctx.fillRect((column + 4) * 5, (row + 4) * 5, 5, 5);
                }
            }
            return canvas.toDataURL().split(",", 2)[1];
        }, request);
        await page.locator("#qr-file").setInputFiles({
            name: "wallet.png", mimeType: "image/png", buffer: Buffer.from(png, "base64"),
        });
        await page.getByRole("status").filter({hasText: "Wallet request scanned"}).waitFor();
        assert.equal(await page.locator("#wallet-request").inputValue(), request);
        await page.getByRole("button", {name: "Preview wallet", exact: true}).click();
        await page.locator("#fingerprint").waitFor();
        assert.match(await page.locator("#fingerprint-value").textContent(), /^[a-f0-9]{16}$/);
        await page.locator("#show-page").check();
        await page.locator("#direct-request").check();
        await page.locator("#publish-nip05").check();
        await page.getByText("Profile details", {exact: true}).click();
        const name = "Fixture <img src=x onerror=alert(1)>";
        await page.locator("#display-name").fill(name);
        await page.getByRole("button", {name: "Confirm and sign"}).click();
        await page.getByRole("status").filter({hasText: "Address saved."}).waitFor();
        const address = await page.locator("#saved-address").textContent();
        const handle = address.split("@")[0];

        const metadata = await page.evaluate(() => window.nostr.signEvent({
            kind: 0, created_at: Math.floor(Date.now() / 1000) - 2,
            content: '{"name":"Original","lud16":"old@example.com","nip05":"owner@example.com","ext":{"integer":99999999999999999999}}',
            tags: [["alt", "Preserve this tag"]],
        }));
        await page.route(origin + "/api/v1/profile-relay/" + metadata.pubkey, (route) => route.fulfill({json: {
            event: metadata, suggestion: {public_key: metadata.pubkey, name: "Original", picture: "https://images.example.com/avatar.png"},
        }}));
        await page.getByRole("button", {name: "Find my signed Nostr profile"}).click();
        await page.getByText("Profile picture URL https://images.example.com/avatar.png").waitFor();
        await page.getByText("Add this address to my Nostr profile").click();
        await page.getByRole("button", {name: "Review profile update"}).click();
        await page.getByRole("status").filter({hasText: "choose replacement"}).waitFor();
        await page.getByLabel("Replace my existing Nostr Lightning address if present").check();
        await page.getByRole("button", {name: "Review profile update"}).click();
        await page.getByText("old@example.com → " + address, {exact: true}).waitFor();
        assert(await page.evaluate(() =>
            document.documentElement.scrollWidth <= document.documentElement.clientWidth),
            "Long Lightning addresses must fit in Nostr profile review.");
        await page.evaluate(() => {
            window.fixtureOriginalSigner = window.nostr.signEvent;
            window.nostr.signEvent = (event) => {
                event.tags.push(["alt", "unexpected signer edit"]);
                return window.fixtureOriginalSigner(event);
            };
        });
        await page.getByRole("button", {name: "Sign profile update"}).click();
        await page.getByRole("status").filter({hasText: "The signer returned a different profile update"}).waitFor();
        await page.evaluate(() => { window.nostr.signEvent = window.fixtureOriginalSigner; });
        await page.getByRole("button", {name: "Sign profile update"}).click();
        const signedUpdate = page.getByLabel("Signed profile update JSON");
        await signedUpdate.waitFor();
        const signed = JSON.parse(await signedUpdate.inputValue());
        assert.equal(signed.pubkey, metadata.pubkey);
        assert.deepEqual(signed.tags, metadata.tags);
        assert.equal(JSON.parse(signed.content).lud16, address);
        assert.equal(JSON.parse(signed.content).nip05, "owner@example.com");
        assert.match(signed.content, /99999999999999999999/);
        await page.route(origin + "/api/v1/profile-relay/publish", async (route) => {
            const update = route.request().postDataJSON();
            assert.equal(update.address, address);
            assert.deepEqual(JSON.parse(update.previous), metadata);
            assert.deepEqual(JSON.parse(update.signed), signed);
            await route.fulfill({json: {accepted: 1, attempted: 2, event_id: signed.id}});
        });
        await page.getByRole("button", {name: "Publish signed update"}).click();
        await page.getByRole("status").filter({hasText: "1 of 2 configured write relays confirmed"}).waitFor();

        const nip05 = await context.request.get(origin + "/.well-known/nostr.json?name=" + handle);
        assert.equal(nip05.headers()["access-control-allow-origin"], "*");
        const directory = await nip05.json();
        assert.match(directory.names[handle], /^[a-f0-9]{64}$/);
        assert.equal(directory.names["synthetic-legacy"].slice(0, 8), "79be667e");
        assert.equal((await context.request.get(origin + "/@unknown")).status(), 404);

        const receivingKey = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        const infoEvent = await page.evaluate(async (key) => window.nostr.signEvent({
            kind: 10019, created_at: Math.floor(Date.now() / 1000), content: "",
            tags: [["mint", "https://mint.example.com", "sat"], ["relay", "wss://relay.example.com"], ["pubkey", key]],
        }), receivingKey);
        await page.getByText("Nutzap receiving details", {exact: true}).click();
        await page.getByRole("button", {name: "Sign to view sharing settings"}).click();
        await page.getByLabel("Signed kind 10019 event JSON").fill(JSON.stringify(infoEvent));
        await page.getByRole("button", {name: "Sign to share receiving details"}).click();
        await page.getByRole("status").filter({hasText: "Nutzap details are enabled"}).waitFor();

        await page.getByRole("link", {name: "Open payment page"}).click();
        await page.getByRole("heading", {name, exact: true}).waitFor();
        assert.equal(await page.locator("#payment img").count(), 0);
        if (process.env.CAS_SITE_BRAND === "lightning-goats") {
            await page.locator("#brand-logo").waitFor();
            assert.equal(await page.locator("#lightning-link").evaluate(node =>
                getComputedStyle(node).backgroundColor), "rgb(247, 147, 26)");
            await page.locator("#brand-logo").evaluate((image) => image.decode());
            assert.equal(await page.locator("#brand-logo").getAttribute("src"), "/cas/assets/lightning-goats.png");
        }
        assert.equal(await page.locator("#payment-address").textContent(), address);
        assert.ok(await page.locator("#lightning-qr").evaluate((node) => node.width > 150));
        assert.ok(await page.locator("#cashu-qr").evaluate((node) => node.width > 150));
        await page.getByRole("heading", {name: "Nutzaps", exact: true}).waitFor();
        assert.equal(await page.locator("#nutzap-key").textContent(), receivingKey);
        if (process.env.CAS_BROWSER_SCREENSHOT) {
            await page.screenshot({path: process.env.CAS_BROWSER_SCREENSHOT, fullPage: true});
        }

        await page.goto(origin + "/cas/inbox");
        await page.getByRole("button", {name: "Sign to view payments"}).click();
        await page.getByRole("heading", {name: "No incoming payments yet"}).waitFor();

        const operation = "00000000-0000-4000-8000-000000000123";
        const recoveryToken = "cashuA" + Buffer.from(JSON.stringify({token: [{mint: "https://mint.example.com", proofs: [
            {id: "fixture", amount: 3, secret: "synthetic-recovery-proof", C: "synthetic-signature"},
        ]}], unit: "sat"})).toString("base64url");
        const inboxFixture = origin + "/api/v1/inbox**";
        await page.route(inboxFixture, async (route) => {
            const req = route.request();
            const path = new URL(req.url()).pathname;
            if (path.endsWith("/challenge")) {
                const {action} = req.postDataJSON();
                const suffix = action === "list" ? "" : "/" + action;
                await route.fulfill({json: {sign_url: origin + "/api/v1/inbox" + suffix + "?challenge=" + "C".repeat(43)}});
            } else if (path.endsWith("/retarget")) {
                const signature = (name) => JSON.parse(Buffer.from(req.headers()[name].slice(6), "base64"));
                const owner = signature("authorization");
                const transport = signature("x-cas-transport-authorization");
                const hash = createHash("sha256").update(req.postData()).digest("hex");
                for (const event of [owner, transport]) {
                    assert.deepEqual(event.tags, [["u", req.url()], ["method", "POST"], ["payload", hash]]);
                }
                assert.notEqual(owner.pubkey, transport.pubkey);
                assert.deepEqual(req.postDataJSON(), {operation, wallet_request: request});
                await route.fulfill({json: {refresh_scheduled: true}});
            } else if (path.endsWith("/export")) {
                assert.deepEqual(req.postDataJSON(), {operation});
                await route.fulfill({json: {token: recoveryToken, sats: 3}});
            } else {
                await route.fulfill({json: {retarget_enabled: true, payments: [{operation, amount_msat: 3000,
                    created_unix: 1900000000, issued: true, proof_state: "unspent", relay_acknowledgments: 0}]}});
            }
        });
        await page.getByRole("button", {name: "Sign to view payments"}).click();
        await page.getByRole("button", {name: "Send to a new inbox"}).click();
        await page.getByLabel("New wallet’s locked request").fill(request);
        await page.getByRole("button", {name: "Sign recovery request as owner"}).click();
        const signTransport = page.getByRole("button", {name: "Sign as the new receiving identity"});
        await signTransport.waitFor();
        await page.evaluate(() => {
            window.fixtureOriginalSigner = window.nostr.signEvent;
            window.nostr.signEvent = window.fixtureRecoverySigner;
        });
        await signTransport.click();
        await page.getByRole("status").filter({hasText: "Delivery to the verified inbox is scheduled"}).waitFor();
        await page.evaluate(() => { window.nostr.signEvent = window.fixtureOriginalSigner; });
        await page.getByRole("button", {name: "Export unspent ecash"}).click();
        const downloadEvent = page.waitForEvent("download");
        await page.getByRole("button", {name: "Download encrypted file"}).click();
        const download = await downloadEvent;
        assert.equal(download.suggestedFilename(), "cashu-recovery.casecash");
        const encryptedFile = fs.readFileSync(await download.path());
        assert.equal(encryptedFile.subarray(0, 8).toString(), "CASREC1\n");
        assert.equal(encryptedFile.includes(recoveryToken), false);
        const displayedCode = page.getByLabel("New recovery code");
        const recoveryCode = await displayedCode.inputValue();
        assert.match(recoveryCode, /^casrk1_[A-Za-z0-9_-]{43}$/);
        await page.getByRole("button", {name: "Clear token"}).click();
        assert.equal(await displayedCode.inputValue(), "");
        await page.unroute(inboxFixture);

        await page.goto(origin + "/cas/recovery");
        await page.getByRole("heading", {name: "Open a Cashu recovery file"}).waitFor();
        const recoveryRequests = [];
        const track = (req) => recoveryRequests.push(req.url());
        page.on("request", track);
        await context.setOffline(true);
        try {
            await page.getByLabel("Encrypted recovery file").setInputFiles({
                name: "cashu-recovery.casecash", mimeType: "application/octet-stream", buffer: encryptedFile,
            });
            const code = page.getByLabel("Saved recovery code");
            await code.fill("casrk1_" + randomBytes(32).toString("base64url"));
            await page.getByRole("button", {name: "Open recovery file", exact: true}).click();
            await page.getByRole("status").filter({hasText: "recovery code does not match"}).waitFor();
            await code.fill(recoveryCode);
            await page.getByRole("button", {name: "Open recovery file", exact: true}).click();
            await page.getByRole("status").filter({hasText: "Recovery file opened"}).waitFor();
            const restoredToken = page.getByLabel("Recovered Cashu token");
            assert.equal(await restoredToken.inputValue(), recoveryToken);
            assert.equal(await code.inputValue(), "");
            await page.getByRole("button", {name: "Clear recovery details"}).click();
            assert.equal(await restoredToken.inputValue(), "");
            assert.deepEqual(recoveryRequests, []);
        } finally {
            page.off("request", track);
            await context.setOffline(false);
        }

        await page.goto(origin + "/cas/setup");
        await page.getByText("Nutzap receiving details", {exact: true}).click();
        await page.getByRole("button", {name: "Sign to view sharing settings"}).click();
        await page.getByRole("button", {name: "Sign to hide receiving details"}).click();
        await page.getByRole("status").filter({hasText: "Nutzap details are hidden"}).waitFor();
        const afterHide = await context.request.get(origin + "/api/v1/address/" + handle);
        assert.equal((await afterHide.json()).nutzap, null);
        await page.getByRole("button", {name: "Load existing settings"}).click();
        await page.getByRole("status").filter({hasText: "Settings loaded."}).waitFor();
        await page.locator("#wallet-request").fill(request);
        await page.getByRole("button", {name: "Preview wallet", exact: true}).click();
        await page.locator("#fingerprint").waitFor();
        await page.locator("#show-page").uncheck();
        await page.locator("#publish-nip05").uncheck();
        await page.getByRole("button", {name: "Confirm and sign"}).click();
        await page.getByRole("status").filter({hasText: "Address saved."}).waitFor();
        assert.equal((await context.request.get(origin + "/@" + handle)).status(), 404);
        const after = await (await context.request.get(origin + "/.well-known/nostr.json?name=" + handle)).json();
        assert.deepEqual(after.names, {"synthetic-legacy": directory.names["synthetic-legacy"]});

        let order;
        let webhookScenario = false;
        let webhookSubscription;
        const overlayToken = "ab".repeat(32);
        const fixtureActions = {
            open: "orders", status: "order-status", entitlement: "entitlement", alias: "alias",
            webhooks: "webhooks", webhook: "webhook", webhook_revoke: "webhook-revoke",
        };
        await page.route(origin + "/api/v1/membership/**", async (route) => {
            const request = route.request();
            const url = new URL(request.url());
            const action = url.pathname.split("/").pop();
            if (action === "catalog") {
                await route.fulfill({json: {accepting_orders: true, amount_sat: 1000, term_seconds: 86400}});
                return;
            }
            if (action === "overlay") {
                assert.equal(url.search, "");
                assert.equal(url.hash, "");
                assert.equal(request.headers().authorization, "Bearer " + overlayToken);
                await route.fulfill({json: {goal_sats: 200, received_sats: 45}});
                return;
            }
            const payload = request.postDataJSON();
            if (action === "challenge") {
                const target = fixtureActions[payload.action];
                assert.ok(target);
                await route.fulfill({json: {sign_url: origin + "/api/v1/membership/" + target + "?challenge=" + "A".repeat(43)}});
                return;
            }
            assert.match(request.headers().authorization, /^Nostr /);
            if (action === "entitlement") {
                const creator = webhookScenario ? {
                    term: {active_until_unix: Math.floor(Date.now() / 1000) + 86400},
                    creator_alias_limit: 2, campaigns: ["fixture-drive"], webhooks_enabled: true,
                } : undefined;
                await route.fulfill({json: {member: null, aliases: [], recent_orders: [], creator}});
            } else if (action === "orders") {
                assert.equal(payload.rail, "cashu");
                assert.equal(payload.alias, "fixture-member");
                order = {
                    operation: payload.operation, rail: "cashu", amount_sat: 1000, alias: payload.alias,
                    checkout: "https://checkout.example.com/checkout/" + payload.operation,
                    expires_unix: Math.floor(Date.now() / 1000) + 600,
                    settled_unix: null, granted_until_unix: null,
                };
                await route.fulfill({json: order});
            } else if (action === "order-status") {
                assert.equal(payload.operation, order.operation);
                await route.fulfill({json: {...order, checkout: null, alias_activated: true,
                    settled_unix: order.expires_unix - 60, granted_until_unix: order.expires_unix + 86400}});
            } else if (action === "webhook") {
                assert.deepEqual(payload, {
                    campaign: "fixture-drive", destination: "https://events.example.com/settlements", share_amount: false,
                });
                webhookSubscription = {id: "00000000-0000-4000-8000-000000000001", ...payload,
                    pending: 1, delivered: 2, exhausted: 0, overflow_count: 0};
                await route.fulfill({json: {id: webhookSubscription.id}});
            } else if (action === "webhooks") {
                await route.fulfill({json: {enabled: true, subscriptions: webhookSubscription ? [webhookSubscription] : []}});
            } else if (action === "webhook-revoke") {
                assert.equal(payload.id, webhookSubscription.id);
                webhookSubscription = undefined;
                await route.fulfill({json: {revoked: true}});
            } else {
                await route.abort();
            }
        });
        await page.goto(origin + "/cas/member");
        await page.getByRole("heading", {name: "Membership", exact: true}).waitFor();
        await page.getByRole("button", {name: "Sign to view membership"}).click();
        await page.getByText("Free plan", {exact: true}).waitFor();
        await page.getByLabel("Payment method").selectOption("cashu");
        await page.getByLabel("Name to reserve with this order (optional)").fill("fixture-member");
        await page.getByRole("button", {name: "Sign to open checkout"}).click();
        const walletLink = page.getByRole("link", {name: "Open Cashu checkout"});
        await walletLink.waitFor();
        assert.equal(await walletLink.getAttribute("href"), order.checkout);
        await page.getByRole("button", {name: "Sign to check status"}).click();
        await page.getByText(/Payment confirmed/).waitFor();
        assert.ok(await walletLink.isHidden());
        webhookScenario = true;
        await page.getByRole("button", {name: "Sign to view membership"}).click();
        await page.getByRole("heading", {name: "Settlement webhooks"}).waitFor();
        await page.getByLabel("HTTPS destination").fill("https://events.example.com/settlements");
        await page.getByRole("button", {name: "Sign to save webhook"}).click();
        await page.getByRole("status").filter({hasText: "Webhook saved"}).waitFor();
        await page.getByRole("button", {name: "Sign to view deliveries"}).click();
        await page.getByText(/1 pending · 2 delivered/).waitFor();
        await page.getByRole("button", {name: "Revoke webhook"}).click();
        await page.getByRole("status").filter({hasText: "Webhook revoked"}).waitFor();
        await page.goto(origin + "/cas/overlay#" + overlayToken);
        await page.getByText("45 / 200 sats", {exact: true}).waitFor();
        assert.equal(await page.locator("#overlay-progress").evaluate((progress) => progress.value), 45);
        assert.equal(new URL(page.url()).hash, "");

        const customDomain = "fixture.example.test";
        let verified = false;
        let accepted = false;
        const automationToken = "cd".repeat(32);
        let automationRecord;
        await page.route(origin + "/api/v1/organization/**", async (route) => {
            const request = route.request();
            const action = new URL(request.url()).pathname.split("/").pop();
            if (action === "available") {
                await route.fulfill({json: {available: true}});
                return;
            }
            const body = request.postDataJSON();
            if (action === "challenge") {
                await route.fulfill({json: {sign_url:
                    origin + "/api/v1/organization/" + body.action.replaceAll("_", "-") + "?challenge=" + "B".repeat(43)}});
                return;
            }
            assert.match(request.headers().authorization, /^Nostr /);
            if (action === "begin") {
                assert.equal(body.domain, customDomain);
                await route.fulfill({json: {name: "_cas." + customDomain + ".", value: "cas-domain-v1=fixture"}});
            } else if (action === "verify") {
                assert.equal(body.domain, customDomain);
                verified = true;
                await route.fulfill({json: {verified}});
            } else if (action === "domains") {
                await route.fulfill({json: {domains: verified ? [{
                    domain: customDomain, routable: true, can_delegate: true, verified_until_unix: 1900000000,
                }] : []}});
            } else if (action === "invitations") {
                await route.fulfill({json: {invitations: [{domain: customDomain, name: "alice", accepted}]}});
            } else if (action === "accept") {
                assert.deepEqual(body, {domain: customDomain, name: "alice"});
                accepted = true;
                await route.fulfill({json: {accepted}});
            } else if (action === "token-create") {
                assert.deepEqual(body, {domain: customDomain, scope: "domain_status", hours: 24, alias: null, share_amount: false});
                automationRecord = {id:"00000000-0000-4000-8000-000000000002", domain:customDomain,
                    scope:"domain_status", expires_unix:1900000000};
                await route.fulfill({json: {id: automationRecord.id, token: automationToken}});
            } else if (action === "tokens") {
                await route.fulfill({json: {tokens: automationRecord ? [automationRecord] : []}});
            } else if (action === "token-revoke") {
                assert.equal(body.id, automationRecord.id);
                automationRecord = undefined;
                await route.fulfill({json: {revoked: true}});
            } else {
                await route.abort();
            }
        });
        await page.goto(origin + "/cas/organization");
        await page.getByRole("heading", {name: "Organization domains"}).waitFor();
        await page.getByLabel("Custom domain", {exact: true}).fill(customDomain);
        await page.getByRole("button", {name: "Sign to start DNS proof"}).click();
        await page.getByRole("heading", {name: "DNS TXT record"}).waitFor();
        assert.equal(await page.locator("#organization-txt-name").inputValue(), "_cas." + customDomain + ".");
        await page.getByRole("button", {name: "Sign to verify DNS"}).click();
        await page.getByRole("status").filter({hasText: "DNS proof verified"}).waitFor();
        await page.getByRole("button", {name: "Sign to view domains"}).click();
        await page.getByText(/fixture.example.test · verified until/).waitFor();
        await page.getByRole("button", {name: "Sign to view invitations"}).click();
        await page.getByRole("button", {name: "Sign to accept", exact: true}).click();
        await page.getByText(/Accepted. Set up your wallet/).waitFor();
        await page.getByLabel("Domain for this token").fill(customDomain);
        await page.getByRole("button", {name: "Sign to create a token for up to 24 hours"}).click();
        const tokenInput = page.getByLabel("New bearer token");
        await tokenInput.waitFor();
        assert.equal(await tokenInput.inputValue(), automationToken);
        await page.getByRole("button", {name: "Clear token"}).click();
        assert.equal(await tokenInput.inputValue(), "");
        await page.getByRole("button", {name: "Sign to view tokens"}).click();
        await page.getByRole("button", {name: "Revoke automation token"}).click();
        await page.getByRole("status").filter({hasText: "Automation token revoked"}).waitFor();
        assert.deepEqual(pageErrors, []);
        console.log("Chromium verified signed wallet setup, profile update export and nutzap disclosure. Synthetic responses covered encrypted inbox export, offline recovery, profile lookup, Creator and Organization controls.");
    } finally {
        await browser.close();
    }
})().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
