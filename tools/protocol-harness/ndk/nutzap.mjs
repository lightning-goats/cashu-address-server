import assert from "node:assert/strict";
import { CashuMint as LegacyMint, CashuWallet as LegacyWallet } from "@cashu/cashu-ts";
import { Mint, Wallet, hasValidDleq } from "cashu-ts-current";
import NDK, { NDKCashuMintList, NDKNutzap, NDKPrivateKeySigner, NDKRelaySet } from "@nostr-dev-kit/ndk";
import { NDKCashuWallet, NDKNutzapMonitor } from "./node_modules/@nostr-dev-kit/ndk-wallet/src/index.ts";

const { socket, funds } = await Bun.stdin.json();
const mint = "https://mint.example.com";
let swaps = 0;

// Send real mint requests to the disposable Unix socket. The client never resolves this origin.
const mintRequest = async ({ endpoint, requestBody, method }) => {
    const url = new URL(endpoint);
    assert.equal(url.origin, mint);
    assert.ok(["/v1/info", "/v1/keysets", "/v1/keys", "/v1/swap", "/v1/checkstate"].includes(url.pathname)
        || /^\/v1\/keys\/[0-9a-f]+$/.test(url.pathname));
    if (url.pathname === "/v1/swap") swaps += 1;
    const response = await fetch("http://localhost" + url.pathname, {
        unix: socket, method: method ?? (requestBody ? "POST" : "GET"),
        headers: { "Content-Type": "application/json" },
        body: requestBody ? JSON.stringify(requestBody) : undefined,
    });
    const data = await response.json();
    if (!response.ok) throw new Error("The fixture mint rejected a wallet request: " + data.detail);
    return data;
};
const cashuMint = new Mint(mint, { customRequest: mintRequest });

// The relay is an in-memory NIP-01 fixture bound to loopback. Each fetch is a fresh subscription.
const events = new Map();
const relay = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    fetch(request, server) {
        if (!server.upgrade(request)) return new Response("Nostr fixture", { status: 426 });
    },
    websocket: {
        message(connection, raw) {
            const [action, first, ...rest] = JSON.parse(String(raw));
            if (action === "EVENT") {
                events.set(first.id, first);
                connection.send(JSON.stringify(["OK", first.id, true, ""]));
            } else if (action === "REQ") {
                for (const event of events.values()) {
                    if (rest.some((filter) => Object.entries(filter).every(([key, values]) => {
                        if (key === "authors") return values.includes(event.pubkey);
                        if (key === "kinds") return values.includes(event.kind);
                        if (key === "ids") return values.includes(event.id);
                        if (key.startsWith("#")) return event.tags.some(([tag, value]) => tag === key.slice(1) && values.includes(value));
                        return key === "limit";
                    }))) connection.send(JSON.stringify(["EVENT", first, event]));
                }
                connection.send(JSON.stringify(["EOSE", first]));
            }
        },
    },
});

const relayUrl = `ws://127.0.0.1:${relay.port}/`;
const sender = NDKPrivateKeySigner.generate();
const recipient = NDKPrivateKeySigner.generate();
const spend = NDKPrivateKeySigner.generate();
const senderNdk = new NDK({ explicitRelayUrls: [relayUrl], signer: sender, enableOutboxModel: false });
const recipientNdk = new NDK({ explicitRelayUrls: [relayUrl], signer: recipient, enableOutboxModel: false });

try {
    await Promise.all([senderNdk.connect(3000), recipientNdk.connect(3000)]);
    const senderRelay = NDKRelaySet.fromRelayUrls([relayUrl], senderNdk);
    const recipientRelay = NDKRelaySet.fromRelayUrls([relayUrl], recipientNdk);
    const recipientUser = await recipient.user();
    const list = new NDKCashuMintList(recipientNdk);
    list.mints = [mint];
    list.relays = [relayUrl];
    list.p2pk = (await spend.user()).pubkey;
    await list.sign();
    assert.equal((await list.publish(recipientRelay)).size, 1);

    const discovered = await senderNdk.fetchEvent({ kinds: [10019], authors: [recipientUser.pubkey] }, {}, senderRelay);
    assert.ok(discovered?.verifySignature(true));
    const receiving = NDKCashuMintList.from(discovered);
    assert.deepEqual(receiving.mints, [mint]);
    assert.deepEqual(receiving.relays, [relayUrl]);
    assert.notEqual(receiving.p2pk, recipientUser.pubkey);

    const oldWallet = new LegacyWallet(new LegacyMint(mint, mintRequest));
    await assert.rejects(oldWallet.loadMint(), /Couldn't verify keyset ID 01/);
    const senderWallet = new Wallet(cashuMint);
    await senderWallet.loadMint();
    const compressed = "02" + receiving.p2pk;
    const { send, keep } = await senderWallet.ops.send(13, funds).asP2PK({ pubkey: compressed }).run();
    assert.equal(keep.length, 0);
    for (const proof of send) {
        assert.equal(JSON.parse(proof.secret)[1].data, compressed);
        assert.ok(hasValidDleq(proof, senderWallet.getKeyset(proof.id)));
    }
    const outgoing = new NDKNutzap(senderNdk);
    outgoing.mint = receiving.mints[0];
    outgoing.recipientPubkey = recipientUser.pubkey;
    outgoing.unit = "sat";
    outgoing.proofs = send;
    await outgoing.sign();
    assert.equal((await outgoing.publish(senderRelay)).size, 1);

    const wire = await recipientNdk.fetchEvent({ kinds: [9321], "#p": [recipientUser.pubkey], "#u": [mint] }, {}, recipientRelay);
    assert.ok(wire?.verifySignature(true));
    assert.equal(wire.id, outgoing.id);
    const incoming = NDKNutzap.from(wire);
    assert.ok(incoming?.isValid);
    assert.equal(incoming.rawP2pk, compressed);
    assert.equal(incoming.amount, 13);
    assert.equal(incoming.unit, "sat");

    const wallet = new NDKCashuWallet(recipientNdk);
    wallet.relaySet = recipientRelay;
    const redeemWallet = new Wallet(cashuMint);
    await redeemWallet.loadMint();
    const monitor = new NDKNutzapMonitor(recipientNdk, recipientUser, { mintList: list });
    monitor.wallet = wallet;
    monitor.relaySet = recipientRelay;
    // NDK supplies the mint and proofs to its v2 wallet API. The v3 fixture also requires the event unit.
    monitor.cashuWallets.set(mint, {
        receive: (token, options) => redeemWallet.receive(
            { ...token, unit: incoming.unit }, { ...options, requireDleq: true },
        ),
    });
    await monitor.redeemNutzap(incoming);
    assert.equal(wallet.balance.amount, 0);
    assert.equal(swaps, 1, "recipient wallet must not swap before it has the lock key");
    await monitor.addPrivkey(spend);
    const result = await monitor.redeemNutzap(incoming);
    assert.equal(result.redeemedAmount, 13);
    assert.equal(wallet.balance.amount, 12);
    assert.equal(swaps, 2);
    assert.equal(monitor.shouldTryRedeem(incoming), false);
    const spent = await redeemWallet.checkProofsStates(incoming.proofs);
    assert.ok(spent.length > 0 && spent.every(({ state }) => state === "SPENT"));
    console.log("NDK signed, discovered and redeemed kind 9321 through the fixture relay and mint: 13 sats face, 12 sats net.");
} finally {
    relay.stop(true);
}
process.exit(0);
