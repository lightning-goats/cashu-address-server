import test from "node:test";
import assert from "node:assert/strict";
import {Amount, JSONInt, getDecodedToken, getEncodedToken} from "@cashu/cashu-ts";
import {forSdk, mintBody, sats, sdkQuote, stored, storedQuote, sum} from "../src/amounts.js";

test("keep a saved numeric proof intact across SDK and encrypted JSON boundaries", () => {
    const original = {id:"fixture", amount:8, secret:"test", witness:"fixture-witness", dleq:{r:"fixture"}};
    const proof = forSdk(structuredClone(original));
    assert.ok(proof.amount instanceof Amount);
    assert.equal(proof.amount.toNumber(), 8);
    assert.equal(original.amount, 8);
    assert.deepEqual(JSON.parse(JSON.stringify(stored(proof))), original);
    assert.deepEqual(stored(original), original);
});

test("quote amount, fee reserve and blank change outputs survive a restart", () => {
    const quote = {amount:8, fee_reserve:4, unit:"sat", quote:"fixture", state:"UNPAID", expiry:999};
    const blank = {amount:0, B_:"fixture"};
    const plan = {quote:storedQuote(sdkQuote(quote)), outputs:[stored(forSdk(blank))]};
    const restored = JSON.parse(JSON.stringify(plan));
    assert.deepEqual(restored, {quote, outputs:[blank]});
    assert.equal(sdkQuote(restored.quote).fee_reserve.toNumber(), 4);
    const wire = body => mintBody({quote:body.quote.quote, outputs:body.outputs.map(forSdk)});
    assert.equal(wire(restored), wire(plan));
    assert.deepEqual(JSON.parse(wire(restored)).outputs, [blank]);
});

test("send whole numeric amounts, including zero, on the mint wire", () => {
    const request = {inputs:[{amount:Amount.from(8)}], outputs:[{amount:Amount.zero()}],
        fee_reserve:Amount.from(2), nonce:"2", other:3n};
    assert.deepEqual(JSON.parse(mintBody(request)), {
        inputs:[{amount:8}], outputs:[{amount:0}], fee_reserve:2, nonce:"2", other:3,
    });
    assert.equal(mintBody(undefined), undefined);
    assert.equal(sats(Amount.from(Number.MAX_SAFE_INTEGER)), Number.MAX_SAFE_INTEGER);
    assert.equal(sum([{amount:8}, {amount:Amount.from(4)}]), 12);
    assert.equal(sum([]), 0);
});

test("reject invalid amounts and overflow without rounding or coercion", () => {
    const tooLarge = 9007199254740993n;
    assert.equal(JSONInt.parse('{"amount":9007199254740993}').amount, tooLarge);
    for (const amount of ["1", null, -1, false, NaN, Infinity, 1.5, Number.MAX_SAFE_INTEGER + 1,
                          tooLarge, Amount.from(tooLarge)]) {
        assert.throws(() => forSdk({amount}));
        assert.throws(() => storedQuote({amount:1, fee_reserve:amount}));
        assert.throws(() => mintBody({inputs:[{amount}]}));
    }
    assert.throws(() => sum([{amount:Number.MAX_SAFE_INTEGER}, {amount:1}]));
});

test("a v4 token resolves its full keyset ID and restores numeric sats", () => {
    const id = "01" + "ab".repeat(32);
    const proof = {id, amount:2, secret:"fixture", C:"02" + "ab".repeat(32)};
    const token = getEncodedToken({mint:"https://mint.example.com", unit:"sat", proofs:[forSdk(proof)]});
    const decoded = getDecodedToken(token, [id]);
    assert.equal(decoded.proofs.length, 1);
    assert.equal(decoded.proofs[0].id, id);
    assert.equal(stored(decoded.proofs[0]).amount, 2);
    assert.throws(() => getDecodedToken(token, ["01" + "cd".repeat(32)]));
});
