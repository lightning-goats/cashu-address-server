// A poll may include spent items until delivery observation catches up.
// Exercise only the public scheduling contract. No keys, tokens or mint.
import {strict as assert} from "node:assert";
import test from "node:test";
import {startAutomaticInbox} from "../src/automatic-inbox.js";
import {CasError} from "../src/cas.js";

const ids = Array.from({length:54}, (_, i) => "00000000-0000-4000-8000-"+String(i+1).padStart(12,"0"));

function start(t, {poll, attempt}) {
    const timers = new Map(), statuses = [], changes = [];
    let canClaim = true;
    t.mock.method(globalThis, "setTimeout", (run, delay) => {
        timers.set(run, delay);
        return run;
    });
    t.mock.method(globalThis, "clearTimeout", handle => timers.delete(handle));
    const state = {};
    const stop = startAutomaticInbox({read:async()=>({state})}, {}, {
        poll, export:attempt, expires:Date.now()+600000,
    }, {
        canClaim:()=>canClaim,
        onChange:result=>changes.push(result),
        onStatus:message=>statuses.push(message),
    });
    t.after(() => {
        stop();
        assert.equal(timers.size,0);
        assert.deepEqual(changes,[]);
    });
    return {
        stop, timers, statuses, state,
        pause(value) { canClaim = !value; },
        async tick() {
            assert.equal(timers.size,1);
            const [[run, delay]] = timers;
            timers.delete(run);
            await run();
            return delay;
        },
    };
}

test("a busy or unreconciled wallet holds its place, locking drops queued work", async t => {
    const visited = [];
    let polls = 0;
    const flow = start(t,{
        async poll() {
            polls++;
            return {operations:ids.slice(0,4)};
        },
        async attempt(id) {
            visited.push(id);
            if (id === ids[1]) flow.pause(true);
            throw new CasError("pending",409);
        },
    });
    await flow.tick();
    await flow.tick();
    await flow.tick();
    assert.deepEqual(visited,ids.slice(0,2));
    flow.pause(false);
    flow.state.restoreCheck = true;
    await flow.tick();
    flow.state.restoreCheck = false;
    flow.state.pending = {kind:"send"};
    await flow.tick();
    assert.deepEqual(visited,ids.slice(0,2));
    delete flow.state.pending;
    await flow.tick();
    assert.equal(polls,1);
    assert.deepEqual(visited,ids.slice(0,4));
    await flow.tick();
    assert.equal(polls,2);
    flow.stop();
    assert.equal(flow.timers.size,0);
});

test("no request after signed poll deadline even with IDs left", async t => {
    let now=0;
    t.mock.method(Date,"now",()=>now);
    const visited = [];
    const flow = start(t,{
        async poll() { return {operations:ids.slice(0,4),expires_in:10}; },
        async attempt(id) {
            visited.push(id);
            throw new CasError("deferred",409);
        },
    });
    await flow.tick();
    now=10000;
    await flow.tick();
    assert.equal(flow.timers.size,0);
    assert.match(flow.statuses.at(-1),/expired/);
    assert.deepEqual(visited,[ids[0]]);
});

test("no credit, retry or follow-up export after the server closes a session", async t => {
    let requests=0;
    const flow = start(t,{
        async poll() { return {operations:ids.slice(0,4)}; },
        async attempt() {
            requests++;
            throw new CasError("new authorization required",401);
        },
    });
    await flow.tick();
    assert.match(flow.statuses.at(-1),/new session/);
    assert.equal(flow.timers.size,0);
    assert.equal(requests,1);
});

test("reject invalid pages before queuing anything", async t => {
    let attempts=0;
    const invalid = [
        {operations:ids}, {operations:[ids[0],ids[0]]}, {operations:[[ids[0]]]},
        {operations:[ids[0]],next_before:ids[1]}, {operations:[],next_before:ids[0]},
        {operations:ids.slice(0,3),next_before:ids[1]},
    ];
    const flow = start(t,{
        async poll() { return invalid.shift(); },
        async attempt() {
            attempts++;
            throw new CasError("unexpected export",404);
        },
    });
    for (let i=0;i<6;i++) await flow.tick();
    assert.equal(invalid.length,0);
    assert.equal(attempts,0);
});

test("a page of unobserved spent receipts cannot hide older ones", async t => {
    let capacity;
    const visited=new Set();
    const flow=start(t,{
        async poll(before) {
            return before ? {operations:ids.slice(50)} : {operations:ids.slice(0,50),next_before:ids[49]};
        },
        async attempt(id) {
            if (!capacity--) throw new CasError("throttled",429);
            visited.add(id);
            throw new CasError("observation pending",409);
        },
    });
    for (let i=0; i<30 && visited.size<ids.length; i++) {
        capacity=5;
        await flow.tick();
    }
    assert.equal(visited.size,ids.length);
});

for (const status of [429,0]) {
    test("reach both pages despite deferred exports and interrupted requests ("+status+")", async t => {
        const polls = [], attempts = [], deferred = [];
        let remaining;
        const flow = start(t,{
            async poll(before) {
                polls.push(before);
                return before ? {operations:ids.slice(50),next_before:null}
                    : {operations:ids.slice(0,50),next_before:ids[49]};
            },
            async attempt(id) {
                attempts.push(id);
                if (!remaining--) throw new CasError("try later",status);
                deferred.push(id);
                throw new CasError("no confirmed unspent proofs",deferred.length%2 ? 409 : 404);
            },
        });
        for (let turn=0; turn<32 && deferred.length<54; turn++) {
            // Two blocked exports, including a retry of the same ID.
            remaining = turn===1 ? 1 : turn===2 ? 0 : 5;
            const prior = polls.length+attempts.length;
            const delay = await flow.tick();
            assert(delay >= 10000);
            if (turn===2 || turn===3) assert(delay >= 22000);
            assert(polls.length+attempts.length-prior <= 2);
        }
        assert.equal(new Set(deferred).size,54);
        assert.deepEqual(deferred,ids);
        assert.deepEqual(polls,[undefined,ids[49]]);
        assert.deepEqual(attempts.slice(2,5),[ids[2],ids[2],ids[2]]);
        // Deferrals apply for this pass only. Revisit a temporarily
        // unavailable export when the next scan begins.
        remaining = 1;
        await flow.tick();
        assert.equal(deferred.at(-1),ids[0]);
    });
}
