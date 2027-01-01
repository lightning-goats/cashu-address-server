import {build} from "esbuild";
import {copyFile, mkdir, writeFile} from "node:fs/promises";

const fixture = process.env.WALLET_FIXTURE === "yes";
const runtime = process.env.WALLET_RUNTIME_CONFIG === "yes";
const canonicalFixture = fixture && process.env.WALLET_FIXTURE_CANONICAL === "yes";
if (fixture && runtime) throw new Error("Fixture builds use disposable build-time configuration.");
const owner = process.env.WALLET_OWNER_PUBKEY ?? "";
const relay = new URL(runtime ? "invalid:" : process.env.WALLET_RECEIVE_RELAY ?? "invalid:");
if (!runtime && (!/^[a-f0-9]{64}$/.test(owner) || relay.protocol !== "wss:" || !relay.hostname ||
    relay.username || relay.password || relay.hash || relay.search || relay.port)) {
    throw new Error("Set the approved NIP-07 public key and WSS receive relay.");
}
const config = {
    ...(runtime ? {} : {owner, relay: relay.href}),
    cas: fixture && !canonicalFixture ? "https://addresses.example.com" : "https://lightning-goats.com",
    mint: fixture ? "https://mint.example.com" : "https://mint.lightning-goats.com",
    origin: fixture && !canonicalFixture ? "https://wallet.fixture.test" : "https://wallet.lightning-goats.com",
    casReceive: process.env.WALLET_CAS_RECEIVE === "yes",
    automaticInbox: process.env.WALLET_AUTOMATIC_INBOX === "yes",
    multipleAccounts: process.env.WALLET_MULTIPLE_ACCOUNTS === "yes",
    internalOnly: process.env.WALLET_INTERNAL_ONLY === "yes",
};
if (config.automaticInbox && !config.casReceive) {
    throw new Error("Automatic inbox requires the approved CAS wallet origin.");
}
if (process.env.WALLET_DELIVERY_RELAY) {
    const deliveryRelay = new URL(process.env.WALLET_DELIVERY_RELAY);
    const signer = process.env.WALLET_DELIVERY_SIGNER_PUBKEY ?? "";
    if (deliveryRelay.protocol !== "wss:" || !deliveryRelay.hostname
        || deliveryRelay.username || deliveryRelay.password || deliveryRelay.port
        || deliveryRelay.search || deliveryRelay.hash
        || (!runtime && (deliveryRelay.href !== relay.href || !/^[a-f0-9]{64}$/.test(signer)))) {
        throw new Error("Set the approved delivery relay and its CAS signing public key.");
    }
    config.deliveryRelay = deliveryRelay.href;
    config.directCashu = process.env.WALLET_DIRECT_CASHU === "yes";
    if (!runtime) config.deliverySigner = signer;
}
if (config.internalOnly && !config.directCashu) throw new Error("Internal-only mode requires Direct Cashu.");
if (process.env.WALLET_AGENT_BRIDGE) {
    const bridge = new URL(process.env.WALLET_AGENT_BRIDGE);
    if (!config.internalOnly || !config.multipleAccounts || bridge.protocol !== "wss:" || bridge.username || bridge.password ||
        bridge.search || bridge.hash || bridge.pathname !== "/wallet-link" || (!fixture && bridge.port) ||
        bridge.href !== process.env.WALLET_AGENT_BRIDGE || bridge.origin === new URL(config.deliveryRelay).origin) {
        throw new Error("Use a dedicated WSS wallet link on an internal-only build.");
    }
    config.agentBridge = bridge.href;
}
const addressOrigins = (process.env.WALLET_LIGHTNING_ADDRESS_ORIGINS ??
    (fixture ? "https://tip.example.com" : config.cas)).split(/\s+/).filter(Boolean);
config.addressOrigins = [...new Set(addressOrigins.map(value => {
    const url = new URL(value);
    if (url.protocol !== "https:" || url.username || url.password || url.port
        || url.pathname !== "/" || url.search || url.hash) {
        throw new Error("Lightning Address destinations must be HTTPS origins.");
    }
    return url.origin;
}))];
const connections = [...new Set([
    "'self'",
    config.mint, ...(config.casReceive || config.directCashu ? [config.cas] : []), ...config.addressOrigins,
    ...(config.agentBridge ? [new URL(config.agentBridge).origin] : []),
    ...(config.deliveryRelay ? [new URL(config.deliveryRelay).origin] : []),
])];
const out = fixture ? "dist-fixture" : "dist";
await mkdir(out, {recursive: true});
await build({
    entryPoints: ["src/app.js"], bundle: true, format: "esm", outfile: `${out}/wallet.js`,
    define: {__WALLET_CONFIG__: JSON.stringify(config), __WALLET_RUNTIME_CONFIG__: JSON.stringify(runtime)}, legalComments: "linked",
});
for (const file of [
    "index.html", "wallet.css", "LICENSES.md", "wallet.webmanifest",
    "wallet-sw.js", "wallet-offline.html", "wallet-icon-192.png", "wallet-icon-512.png",
]) await copyFile(file, `${out}/${file}`);
for (const file of ["qrcode.LICENSE", "jsQR.LICENSE"]) await copyFile(`../web/vendor/${file}`, `${out}/${file}`);
await writeFile(`${out}/CONTENT-SECURITY-POLICY.txt`,
    `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; manifest-src 'self'; worker-src 'self'; connect-src ${connections.join(" ")}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\n`);
for (const [path, name] of [
    ["@cashu/cashu-ts/LICENSE-MIT", "cashu-ts-MIT"],
    ["@cashu/cashu-ts/LICENSE-APACHE", "cashu-ts-Apache-2.0"],
    ["@noble/ciphers/LICENSE", "noble-ciphers-MIT"],
    ["@noble/curves/LICENSE", "noble-curves-MIT"],
    ["@noble/hashes/LICENSE", "noble-hashes-MIT"],
    ["nostr-tools/LICENSE", "nostr-tools-Unlicense"],
    ["@scure/base/LICENSE", "scure-base-MIT"],
    ["@scure/bip32/LICENSE", "scure-bip32-MIT"],
    ["@scure/bip39/LICENSE", "scure-bip39-MIT"],
]) await copyFile(`node_modules/${path}`, `${out}/${name}.txt`);
