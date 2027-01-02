// Run in a clean Node process. Never connect a live mint or real relay.
import assert from "node:assert/strict";
import "fake-indexeddb/auto";
import {IDBFactory} from "fake-indexeddb";
import {generateSecretKey, getPublicKey, verifyEvent} from "nostr-tools/pure";
import {startAutomaticClaims} from "../../src/automatic-claims.js";
import {confirmCashuSend, recoverCashuSend, reviewCashuSend} from "../../src/cashu-send.js";
import {findDirectRecipient, sameDirectRecipient} from "../../src/direct-cashu.js";
import {deliverDirectCashu} from "../../src/direct-delivery.js";
import {createVault, restoreVault, unlockVault} from "../../src/vault.js";
import {balance, newWallet, receiveRequest, reconcileRestored, recoverPending} from "../../src/wallet.js";
import {failure, fixture} from "./fixture.mjs";
import {choose,recheck} from "./route.mjs";

const mint = "https://mint.invalid", cas = "https://wallet.example.org", relay = "wss://relay.invalid/";
const localFetch = globalThis.fetch;
const {rpc, close} = fixture(process.argv[2]);
const snapshot = () => rpc({op:"snapshot"});
let stage = "start", loseSwap = false, directory, relayMode, rateFault, duringSwap;
const gifts = new Map(), attempts = [];

globalThis.fetch = async (url, {method, body}) => {
    assert(url instanceof URL);
    if (url.origin === cas) {
        assert.equal(method, "GET");
        assert.equal(url.pathname, "/api/v1/direct-cashu/" + directory.address.split("@")[0]);
        return Response.json(directory);
    }
    assert.equal(url.origin, mint);
    const reply = await rpc({op:"http", method, path:url.pathname, body:body && JSON.parse(body)});
    if (duringSwap && url.pathname === "/v1/swap") {
        const check = duringSwap;
        duringSwap = undefined;
        await check();
    }
    if (rateFault && url.pathname === "/v1/keysets") {
        for (const k of reply.keysets) {
            if (rateFault === "missing") delete k.input_fee_ppk;
            else k.input_fee_ppk = 100;
        }
    }
    if (loseSwap && url.pathname === "/v1/swap") {
        loseSwap = false;
        throw new Error("test lost committed swap reply");
    }
    return Response.json(reply);
};

// A store-and-forward double, including rejection before storage and loss of OK.
globalThis.WebSocket = class extends EventTarget {
    constructor(url) {
        super();
        assert.equal(url, relay);
        queueMicrotask(() => this.dispatchEvent(new Event("open")));
    }
    reply(frame) {
        queueMicrotask(() => this.dispatchEvent(new MessageEvent("message", {data: JSON.stringify(frame)})));
    }
    send(message) {
        const [verb, id, filter] = JSON.parse(message);
        if (verb === "REQ") {
            assert.deepEqual(filter.kinds,[1059]);
            for (const gift of gifts.values()) {
                if (gift.tags.some(([k, p]) => k === "p" && filter["#p"].includes(p))) {
                    this.reply(["EVENT", id, gift]);
                    this.reply(["EVENT", id, gift]);
                }
            }
            this.reply(["EOSE",id]);
        } else if (verb === "EVENT") {
            assert.equal(id.kind, 1059);
            assert(verifyEvent(id));
            attempts.push(message);
            if (relayMode !== "refuse") gifts.set(id.id, id);
            if (relayMode === "lost") this.close();
            else this.reply(["OK", id.id, relayMode === "accept", ""]);
        } else assert.equal(verb,"CLOSE");
    }
    close() {
        if (!this.closed) {
            this.closed = true;
            queueMicrotask(() => this.dispatchEvent(new Event("close")));
        }
    }
};

async function account(name, proofs = []) {
    const config = {owner:getPublicKey(generateSecretKey()), multipleAccounts:true, directCashu:true, internalOnly:true,
        deliveryRelay:relay, relay, mint, cas};
    const password = crypto.randomUUID();
    const session = await createVault(config, password, {...newWallet(),proofs});
    return {address:name+"@wallet.example.org", config, password, session,
        async reopen() { this.session = await unlockVault(config,password); },
        async state() { return (await this.session.read()).state; }};
}

async function claim(receiver) {
    let stop, timeout;
    try {
        return await new Promise((resolve,reject) => {
            timeout = setTimeout(() => reject(new Error("claim timeout")), 9000);
            stop = startAutomaticClaims(receiver.session, receiver.config, {
                canClaim:() => true, onChange:resolve, onStatus() {},
            });
        });
    } finally {
        clearTimeout(timeout);
        stop?.();
    }
}

async function stale(sender, box) {
    const live = globalThis.indexedDB;
    globalThis.indexedDB = new IDBFactory();
    try {
        const backup = new Blob([JSON.stringify(box)]);
        const restored = await restoreVault(sender.config, sender.password, backup);
        const old = (await restored.read()).state;
        assert.equal(old.restoreCheck, true);
        await assert.rejects(reviewCashuSend(restored, sender.config, 1), /restored wallet/);
        const checked = await reconcileRestored(restored, sender.config);
        assert.deepEqual(checked, {kind:"checked", spent:old.proofs.length});
        assert.equal(balance((await restored.read()).state), 0);
    } finally {
        globalThis.indexedDB = live;
    }
}

async function leg(sender, receiver, sats) {
    const before = await snapshot();
    const {box:backup, state:start} = await sender.session.read();
    const other = await receiver.state();
    assert.equal(balance(start), sats);
    assert.equal(balance(other), 0);
    stage = "address lookup and review";
    directory = {address:receiver.address, direct_request:receiveRequest(other,receiver.config)};
    const lookup = () => findDirectRecipient(receiver.address, sender.config);
    const request = directory.direct_request;
    directory.direct_request = receiveRequest(other,{...receiver.config, relay:"wss://different.invalid/"});
    await assert.rejects(lookup(), /invalid or uses an unsupported/);
    directory.direct_request = receiveRequest(other,{...receiver.config, mint:"https://different.invalid"});
    await assert.rejects(lookup(), /invalid or uses an unsupported/);
    directory.direct_request = request;
    const recipient = await lookup();
    assert.equal(recipient.mint,mint);
    const intent = {method:"address",address:receiver.address,amount:sats};
    const chosen = await choose(sender.session,sender.config,intent);
    assert.equal(chosen.kind,"direct");
    assert(sameDirectRecipient(recipient,chosen.recipient));
    const review = chosen.swap;
    assert.equal(review.pending.fees,0);
    assert.equal(review.recipientFee,0);
    directory.direct_request = receiveRequest(newWallet(),receiver.config);
    assert(!sameDirectRecipient(recipient,await lookup()));
    await assert.rejects(confirmCashuSend(sender.session, sender.config, review), /internal route changed/);
    await assert.rejects(recheck(sender.session,sender.config,intent,chosen),/Review required/);
    assert.equal((await sender.session.read()).box.revision, backup.revision);
    assert.deepEqual(await snapshot(),before);
    directory.direct_request = request;
    assert(sameDirectRecipient(recipient,await lookup()));
    stage = "lost sender reply";
    loseSwap = true;
    const prepared = await recheck(sender.session,sender.config,intent,chosen);
    assert.equal(prepared,review);
    const pending = await confirmCashuSend(sender.session,sender.config,prepared);
    assert.equal(pending.kind,"pending");
    assert(!loseSwap);
    assert.equal((await sender.state()).pending.id,review.pending.id);
    assert.deepEqual(await choose(sender.session,sender.config,intent),{kind:"reconcile"});
    await assert.rejects(confirmCashuSend(sender.session,sender.config,review));
    await rpc({op:"reopen"});
    await sender.reopen();
    stage = "sender restore";
    const handoff = await recoverCashuSend(sender.session,sender.config);
    assert.equal(handoff.kind,"ready");
    assert.equal(handoff.id,review.pending.id);
    assert.equal(balance(await sender.state()),0);
    assert.equal((await recoverCashuSend(sender.session,sender.config)).kind,"empty");
    stage = "stale sender restore";
    await stale(sender,backup);

    stage = "offline refusal and lost acknowledgment";
    const count = gifts.size, first = attempts.length;
    const deliver = () => deliverDirectCashu(sender.session,sender.config,handoff.id);
    relayMode = "refuse";
    await assert.rejects(deliver());
    assert.equal(gifts.size,count);
    await sender.reopen();
    relayMode = "lost";
    await assert.rejects(deliver());
    assert.equal(gifts.size,count+1);
    assert.equal(balance(await receiver.state()),0);
    await sender.reopen();
    // The original recipient is offline and the address has since rotated.
    // Only the saved encrypted event for the original destination is safe.
    directory.direct_request = receiveRequest(newWallet(),receiver.config);
    relayMode = "accept";
    await deliver();
    assert.equal(attempts.length-first,3);
    assert.equal(new Set(attempts.slice(first)).size,1);
    assert.equal(gifts.size,count+1);
    assert.equal((await sender.state()).outbox.at(-1).delivered,true);

    stage = "lost recipient reply";
    loseSwap = true;
    await receiver.reopen();
    assert.equal((await claim(receiver)).kind,"pending");
    assert(!loseSwap);
    assert.equal(balance(await receiver.state()),0);
    assert((await receiver.state()).pending.automatic);
    stage = "recipient restore and replay";
    await rpc({op:"reopen"});
    await receiver.reopen();
    assert.deepEqual(await recoverPending(receiver.session,receiver.config), {kind:"credited",sats});
    await receiver.reopen();
    assert.deepEqual(await claim(receiver),{kind:"duplicate",sats:0});
    assert.equal(balance(await receiver.state()),sats);
    for (const [user, original, direction] of [[sender,start,"sent"],[receiver,other,"received"]]) {
        const {pending, activity} = await user.state();
        assert.equal(pending,null);
        assert.equal(activity.length,(original.activity?.length ?? 0)+1);
        const entry = activity.at(-1);
        assert(entry.direct && entry.operation);
        assert.deepEqual([entry.type,entry.direction,entry.amount,entry.fee],["cashu",direction,sats,0]);
    }
    stage = "issuer accounting";
    assert.deepEqual(await snapshot(), {...before,swaps:before.swaps+2,restores:before.restores+2});
}

async function ordinary() {
    for (const sats of [1,21,100]) {
        stage = "synthetic funding";
        const alice = await account("alice",await rpc({op:"fund",sats}));
        const bob = await account("bob");
        await leg(alice,bob,sats);
        await leg(bob,alice,sats);
        console.log("PASS", sats, "sat wallet round trip, loss at both swaps and delivery, no extra claim");
    }
    const end = await snapshot();
    assert.deepEqual([end.outstanding,end.fees,end.backing,end.swaps,end.restores],[122,0,122,12,12]);
    assert.equal(end.calls.created,3);
    console.log("PASS 122 backed, 0 fees, 12 committed swaps, 12 restores, 6 unique gifts");
}

try {
    if (["--mcp","--mcp-shared","--mcp-send-first"].includes(process.argv[3])) {
        const {trial} = await import("../../agent/test-channel.mjs");
        const apps = process.argv[3] !== "--mcp" ?
            (await import("./protocol/mcp-reservation.mjs")).openApps : undefined;
        await trial({localFetch,account,claim,rpc,snapshot,gifts,attempts,IDBFactory,apps,
            sendFirst:process.argv[3] === "--mcp-send-first",
            configure(opts) {
                if ("directory" in opts) directory = opts.directory;
                if ("loseSwap" in opts) loseSwap = opts.loseSwap;
                if ("relayMode" in opts) relayMode = opts.relayMode;
                if ("rateFault" in opts) rateFault = opts.rateFault;
                if ("duringSwap" in opts) duringSwap = opts.duringSwap;
                if ("stage" in opts) stage = opts.stage;
            }});
    } else {
        assert.equal(process.argv.length,3);
        await ordinary();
    }
} catch (e) {
    failure(stage,e);
} finally {
    await close().catch(e => failure("fixture close",e));
}
