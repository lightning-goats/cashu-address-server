// A fresh worker receives only disposable words and the test mint origin.
// No vault, prior keyset IDs, counters, receipts or pending plans are passed.
import {parentPort,workerData} from "node:worker_threads";
import assert from "node:assert/strict";
import {hasValidDleq,mnemonicToSeedSync,Wallet} from "@cashu/cashu-ts";
import {stored} from "../../src/amounts.js";
import {openMint} from "../../src/wallet.js";

const pending = new Map();
let serial = 0;
globalThis.fetch = (url, {method,body}) => new Promise(resolve=>{
    assert.equal(url.origin,workerData.mint);
    const id = ++serial;
    pending.set(id,resolve);
    parentPort.postMessage({id,path:url.pathname,method,body:body && JSON.parse(body)});
});
parentPort.on("message",({id,data})=>{
    const resolve = pending.get(id);
    pending.delete(id);
    resolve(Response.json(data));
});

async function scan() {
    const mint = (await openMint(workerData.mint)).mint;
    const wallet = new Wallet(mint,{bip39seed:mnemonicToSeedSync(workerData.words)});
    await wallet.loadMint();
    const recovered = [];
    const counters = [];
    for (const {id,unit} of wallet.keyChain.getKeysets()) {
        if (unit !== "sat") continue;
        const keyset = await wallet.keyChain.ensureKeysetKeys(id);
        let high = -1;
        // Fixed synthetic range deliberately includes a gap and retired keys.
        for (const start of [0,32,64]) {
            const {proofs,lastCounterWithSignature} = await wallet.restore(start,32,{keysetId:id});
            if (lastCounterWithSignature !== undefined) high = Math.max(high,lastCounterWithSignature);
            assert(proofs.every(p=>p.id === id && p.dleq && hasValidDleq(p,keyset)));
            recovered.push(...proofs);
        }
        counters.push([id,high+1]);
    }
    assert.equal(new Set(recovered.map(p=>p.secret)).size,recovered.length);
    const {unspent,pending:held,spent} = recovered.length ?
        await wallet.groupProofsByState(recovered) : {unspent:[],pending:[],spent:[]};
    assert.equal(unspent.length+spent.length,recovered.length);
    assert.equal(held.length,0);
    return {proofs:unspent.map(stored), spent:spent.length, counters};
}
try {
    parentPort.postMessage({result:await scan()});
} catch (error) {
    const line = error.stack.match(/seed-worker.mjs:(\d+)/)?.[1];
    parentPort.postMessage({failure:[error.constructor.name,line]});
} finally { parentPort.close(); }
