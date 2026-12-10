const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const http = require("node:http");
const path = require("node:path");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);

const dist = path.resolve(process.argv[2] ?? "dist-fixture");
const mime = new Map([
    ["/", "text/html"],
    ["/wallet.webmanifest", "application/manifest+json"],
    ["/wallet-sw.js", "application/javascript"],
    ["/wallet.js", "application/javascript"],
    ["/wallet.css", "text/css"],
    ["/wallet-offline.html", "text/html"],
    ["/wallet-icon-192.png", "image/png"],
    ["/wallet-icon-512.png", "image/png"],
]);

async function check() {
    const csp = (await fs.readFile(path.join(dist, "CONTENT-SECURITY-POLICY.txt"), "utf8")).trim();
    const retirement = await fs.readFile(path.join(__dirname, "../operator/retire-worker.js"));
    let rolledBack = false;
    const server = http.createServer(async (request, response) => {
        const type = mime.get(request.url);
        if (!type) {
            response.writeHead(404).end();
            return;
        }
        const asset = request.url === "/" ? "index.html" : request.url.slice(1);
        const body = rolledBack && asset === "wallet-sw.js" ? retirement
            : rolledBack && asset === "index.html" ? Buffer.from("<h1>Predecessor wallet</h1>")
            : await fs.readFile(path.join(dist, asset)).catch(() => null);
        if (!body) {
            response.writeHead(404).end();
            return;
        }
        response.writeHead(200, {"Content-Type": type, "Cache-Control": "no-store", "Content-Security-Policy": csp});
        response.end(body);
    });
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    try {
        const browser = await chromium.launch();
        try {
            const context = await browser.newContext();
            const page = await context.newPage();
            const origin = "http://127.0.0.1:" + server.address().port;
            await page.goto(origin);
            await page.getByRole("heading", {name: "Cashu Wallet"}).waitFor();
            await page.waitForFunction(() => Boolean(navigator.serviceWorker.controller));
            const cdp = await context.newCDPSession(page);
            const {errors, data} = await cdp.send("Page.getAppManifest");
            assert.deepEqual(errors, []);
            const manifest = JSON.parse(data);
            assert.equal(manifest.display, "standalone");
            assert.equal(manifest.start_url, "/");
            assert.equal(manifest.scope, "/");
            for (const [index, size] of [192, 512].entries()) {
                const dimensions = await page.evaluate(async src => {
                    const icon = new Image();
                    icon.src = src;
                    await icon.decode();
                    return [icon.naturalWidth, icon.naturalHeight];
                }, manifest.icons[index].src);
                assert.deepEqual(dimensions, [size, size]);
            }
            const cacheEntries = await page.evaluate(async () => {
                const names = await caches.keys();
                return (await Promise.all(names.map(async name => (await caches.open(name)).keys())))
                    .flat().map(request => new URL(request.url).pathname);
            });
            assert.deepEqual(cacheEntries, ["/wallet-offline.html"]);
            await context.setOffline(true);
            await page.reload();
            await page.getByRole("heading", {name:"Wallet offline"}).waitFor();
            assert.equal(await page.getByLabel("Wallet passphrase").count(), 0);
            await context.setOffline(false);
            await page.getByRole("link", {name:"Try again"}).click();
            await page.getByRole("heading", {name:"Cashu Wallet"}).waitFor();
            console.log("Standalone manifest, icon dimensions, offline-only cache, and online recovery passed.");

            await page.evaluate(() => new Promise((resolve, reject) => {
                const request = indexedDB.open("wallet-test-state", 1);
                request.onupgradeneeded = () => request.result.createObjectStore("wallet").put("keep", "pending");
                request.onsuccess = () => { request.result.close(); resolve(); };
                request.onerror = () => reject(request.error);
            }));
            await context.setOffline(true);
            rolledBack = true;
            await page.reload();
            await page.getByRole("heading", {name:"Wallet offline"}).waitFor();
            await context.setOffline(false);
            await page.getByRole("link", {name:"Try again"}).click();
            await page.getByRole("heading", {name:"Predecessor wallet"}).waitFor();
            await page.evaluate(async () => {
                const registration = await navigator.serviceWorker.getRegistration();
                await registration?.update();
            });
            await page.waitForFunction(async () => !await navigator.serviceWorker.getRegistration()
                && !(await caches.keys()).some(name => name.startsWith("lightning-goats-wallet-offline-")));
            await page.reload();
            await page.getByRole("heading", {name:"Predecessor wallet"}).waitFor();
            const pending = await page.evaluate(() => new Promise((resolve, reject) => {
                const request = indexedDB.open("wallet-test-state");
                request.onsuccess = () => {
                    const db = request.result;
                    const saved = db.transaction("wallet").objectStore("wallet").get("pending");
                    saved.onsuccess = () => { db.close(); resolve(saved.result); };
                    saved.onerror = () => { db.close(); reject(saved.error); };
                };
                request.onerror = () => reject(request.error);
            }));
            assert.equal(pending, "keep");
            console.log("Retired the worker after reconnect and preserved wallet-origin IndexedDB.");
        } finally {
            await browser.close();
        }
    } finally {
        server.close();
    }
}

check().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
