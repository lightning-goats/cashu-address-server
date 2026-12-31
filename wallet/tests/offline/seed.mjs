// Prove NUT-13 recovery separately from legacy encrypted-vault recovery.
import assert from "node:assert/strict";
import {Worker} from "node:worker_threads";
import "fake-indexeddb/auto";
import {IDBFactory} from "fake-indexeddb";
import {generateMnemonic} from "@scure/bip39";
import {wordlist} from "@scure/bip39/wordlists/english.js";
import {getDecodedToken,hasValidDleq,mnemonicToSeedSync,Wallet} from "@cashu/cashu-ts";
import {stored,sum} from "../../src/amounts.js";
import {balance,importToken,newWallet,openMint,publicKey,reconcileRestored} from "../../src/wallet.js";
import {createVault,restoreVault} from "../../src/vault.js";
import {confirmCashuSend,readCashuHandoff,recoverCashuSend,reviewCashuSend} from "../../src/cashu-send.js";
import {fixture,failure} from "./fixture.mjs";

const mint = "https://mint.invalid";
const {rpc,close} = fixture(process.argv[2]);
const words = generateMnemonic(wordlist,128);
let stage = "seed",lost = false;
globalThis.fetch = async (url,{method,body}) => {
    assert.equal(url.origin,mint);
    const data = await rpc({op:"http",path:url.pathname,method,body:body && JSON.parse(body)});
    if (lost && url.pathname === "/v1/swap") {
        lost = false;
        throw new Error("lost swap response");
    }
    return Response.json(data);
};
async function seeded() {
    const sdk = new Wallet((await openMint(mint)).mint,{bip39seed:mnemonicToSeedSync(words)});
    await sdk.loadMint();
    return sdk;
}
async function deposit(sats,counter) {
    const inputs = await rpc({op:"fund",sats});
    const sdk = await seeded();
    const plan = await sdk.prepareSwapToSend(sats,inputs,{},{
        send:{type:"deterministic",counter},keep:{type:"random"},
    });
    const {send,keep} = await sdk.completeSwap(plan);
    const keyset = await sdk.keyChain.ensureKeysetKeys(plan.keysetId);
    assert(keep.length === 0 && sum(send) === sats && send.every(p=>hasValidDleq(p,keyset)));
    return send.map(stored);
}
async function scan(phrase) {
    const worker = new Worker(new URL("./seed-worker.mjs",import.meta.url),{
        env:{},workerData:{words:phrase,mint},
    });
    let result;
    await new Promise((resolve,reject)=>{
        worker.once("error",reject);
        worker.once("exit",status=>status===0 && result ? resolve() : reject(new Error("scan failed")));
        worker.on("message",async ({id,path,method,body,result:found,failure:err})=>{
            try {
                if (found) { result = found; return; }
                if (err) { stage = "worker "+err.join(" "); throw new Error("worker stopped"); }
                assert(method === "GET" || ["/v1/restore","/v1/checkstate"].includes(path));
                worker.postMessage({id,data:await rpc({op:"http",path,method,body})});
            } catch (error) {
                await worker.terminate();
                reject(error);
            }
        });
    });
    return result;
}

async function run() {
    assert.equal(words.split(" ").length,12);
    const first = await deposit(1,0);
    const middle = await deposit(21,80);
    const old = first[0].id;
    stage = "second test keyset";
    await rpc({op:"rotate"});
    await rpc({op:"reopen"});
    const last = await deposit(100,0);
    const current = last[0].id;
    assert.notEqual(current,old);
    stage = "fresh seed-only scan";
    await rpc({op:"reopen"});
    const wrongWords = await scan(generateMnemonic(wordlist,128));
    assert.equal(wrongWords.proofs.length,0);
    const restored = await scan(words);
    const counters = new Map(restored.counters);
    assert.equal(counters.get(old),80+middle.length);
    assert.equal(counters.get(current),last.length);
    assert.equal(sum(restored.proofs),122);
    assert.equal(restored.spent,0);
    const ids = list => list.map(p=>p.secret).sort();
    assert.deepEqual(ids(restored.proofs),ids([...first,...middle,...last]));
    console.log("PASS 12 words, 2 test keysets, empty middle batch, 122 spendable, wrong seed empty");

    // Keep the reference wallet's random handoff outside seed recovery.
    // Use the restored one sat from the retired keyset and preserve both
    // the pre-send and pending encrypted vaults for separate recovery tests.
    stage = "spend after restore";
    const config = {mint,owner:crypto.randomUUID(),multipleAccounts:true};
    const password = crypto.randomUUID();
    const session = await createVault(config,password,{...newWallet(),proofs:restored.proofs});
    const backup = async () => new Blob([JSON.stringify((await session.read()).box)]);
    const before = await backup();
    const receiver = newWallet();
    const recipient = publicKey(receiver.spending);
    const review = await reviewCashuSend(session,config,1,{mint,spendingKey:recipient});
    assert.equal(review.pending.fees,0);
    // Both the 1 and 21 sat deposits contain a single-sat proof.
    // Selection order is not contractual. Track the exact selected input.
    assert.equal(review.pending.inputs.length,1);
    const [spent] = review.pending.inputs;
    assert.equal(spent.amount,1);
    assert.equal(spent.id,old);
    const prior = [...first,...middle].find(p=>p.secret===spent.secret);
    assert(prior && prior.C===spent.C);
    console.log("PASS exact retired-keyset input from",prior.secret===first[0].secret?1:21,"sat batch");
    lost = true;
    assert.equal((await confirmCashuSend(session,config,review)).kind,"pending");
    assert(!lost);
    const pending = await backup();
    await rpc({op:"reopen"});
    const second = await scan(words);
    assert.equal(sum(second.proofs),121);
    assert.equal(second.spent,1);
    assert.equal(new Map(second.counters).get(old),80+middle.length);
    assert.deepEqual(ids(second.proofs),ids(restored.proofs.filter(p=>p.secret!==spent.secret)));
    console.log("PASS restored sat spent once, seed rescan 121 available, handoff excluded");

    stage = "separate pre-send encrypted restore";
    globalThis.indexedDB = new IDBFactory();
    const stale = await restoreVault(config,password,before);
    assert.deepEqual(await reconcileRestored(stale,config),{kind:"checked",spent:1});
    assert.equal(balance((await stale.read()).state),121);
    assert.deepEqual(await recoverCashuSend(stale,config),{kind:"empty"});
    stage = "pending encrypted restore";
    globalThis.indexedDB = new IDBFactory();
    const pendingWallet = await restoreVault(config,password,pending);
    assert.equal((await reconcileRestored(pendingWallet,config)).kind,"pending-operation");
    const handoff = await recoverCashuSend(pendingWallet,config);
    assert.equal(handoff.kind,"ready");
    assert.equal(handoff.id,review.pending.id);
    assert.equal((await reconcileRestored(pendingWallet,config)).kind,"checked");
    assert.equal(balance((await pendingWallet.read()).state),121);
    const token = await readCashuHandoff(pendingWallet,config,handoff.id);
    const output = getDecodedToken(token,[...counters.keys()]);
    assert(output.proofs.every(p=>p.id === current));
    assert.equal(sum(output.proofs),1);
    const payee = {...config,owner:crypto.randomUUID()};
    const pass = crypto.randomUUID();
    const other = await createVault(payee,pass,receiver);
    const imported = new Blob([JSON.stringify((await other.read()).box)]);
    const unable = await createVault({...config,owner:crypto.randomUUID()},pass,newWallet());
    await assert.rejects(importToken(unable,payee,token,true),/locked/);
    globalThis.indexedDB = new IDBFactory();
    const recovered = await restoreVault(payee,pass,imported);
    await reconcileRestored(recovered,payee);
    assert.deepEqual(await importToken(recovered,payee,token,true),{kind:"credited",sats:1});
    assert.deepEqual(await importToken(recovered,payee,token,true),{kind:"duplicate",sats:0});
    const snap = await rpc({op:"snapshot"});
    assert.deepEqual([snap.outstanding,snap.fees,snap.backing,snap.swaps],[122,0,122,5]);
    console.log("PASS stale and pending vaults distinct, original P2PK key required, 1 recipient credit, replay 0");
}

try { await run(); }
catch (error) { failure(stage,error); }
finally { await close().catch(error=>failure("close",error)); }
