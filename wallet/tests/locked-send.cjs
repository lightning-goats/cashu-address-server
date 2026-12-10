const assert = require("node:assert/strict");
const fs = require("node:fs");
const {chromium} = require(process.env.CAS_PLAYWRIGHT_MODULE);

const [origin, fundingPath] = process.argv.slice(2);
const funding = JSON.parse(fs.readFileSync(fundingPath, "utf8"));
const aOwner = "11".repeat(32);
const bOwner = "22".repeat(32);
const aPassphrase = "fixture payer password only";
const bPassphrase = "fixture recipient password only";

function call(page, method, ...args) {
    return page.evaluate(([method,args]) => globalThis.fixtureWallet[method](...args), [method,args]);
}

async function run() {
    const browser = await chromium.launch({headless:true,args:["--disable-background-networking"]});
    try {
        const payer = await browser.newContext({serviceWorkers:"block"});
        const recipient = await browser.newContext({serviceWorkers:"block"});
        let swaps = 0;
        let accepted = 0;
        let dropped = 0;
        let refused = 0;
        await Promise.all([payer, recipient].map(context => context.route("**/*", async route => {
            const url = new URL(route.request().url());
            if (url.origin !== origin) return route.abort();
            if (url.pathname !== "/v1/swap") return route.continue();
            swaps++;
            const reply = await route.fetch({maxRedirects:0,maxRetries:0});
            if (reply.ok()) {
                accepted++;
                if (accepted === 1) {
                    assert.equal(context,payer);
                    dropped++;
                    return route.abort("failed");
                }
            } else refused++;
            return route.fulfill({response:reply});
        })));
        const a = await payer.newPage();
        const b = await recipient.newPage();
        await Promise.all([a.goto(origin),b.goto(origin)]);
        await call(a,"open",aOwner,aPassphrase,true,funding);
        await call(b,"open",bOwner,bPassphrase,true);
        const bLock = await call(b,"recipient");
        const aLock = await call(a,"recipient");
        assert.notEqual(aLock.spendingKey,bLock.spendingKey);
        const destination = await call(b,"direct","recipient@example.com","fixture-request");
        assert.equal(destination.spendingKey,bLock.spendingKey);
        const before = await call(a,"snapshot");
        await assert.rejects(call(a,"review",2,{...bLock,mint:"https://wrong.example.com"}),/configured mint/);
        await assert.rejects(call(a,"review",2,{...bLock,spendingKey:"02"+"ff".repeat(32)}),/invalid/);
        assert.deepEqual(await call(a,"snapshot"),before);
        assert.deepEqual(await call(a,"review",2,bLock),{amount:2,fee:1});
        await assert.rejects(call(a,"review",2,{...destination,transportKey:"ff".repeat(32)}),/transport key/);
        assert.deepEqual(await call(a,"review",2,destination,true),{amount:2,fee:1});
        assert.equal(swaps,0);

        assert.deepEqual(await call(a,"confirm"),{kind:"pending"});
        assert.equal(dropped,1);
        assert.equal((await call(a,"snapshot")).pending,"send");
        assert.deepEqual(await call(a,"savedDirect"),destination);
        await a.reload();
        await call(a,"open",aOwner,aPassphrase,false);
        assert.deepEqual(await call(a,"savedDirect"),destination);
        const recovered = await call(a,"recover");
        assert.deepEqual(recovered,{kind:"ready",id:recovered.id,handoff:{id:recovered.id,amount:2,direct:destination}});
        assert.deepEqual(await call(a,"savedDirect",recovered.id),destination);
        await a.reload();
        await call(a,"open",aOwner,aPassphrase,false);
        assert.deepEqual(await call(a,"savedDirect",recovered.id),destination);
        assert.equal(swaps,1);
        assert.equal((await call(a,"snapshot")).balance,5);

        const lockToken = await call(a,"handoff",recovered.id);
        const locked = await call(a,"inspect",lockToken);
        assert.equal(locked.mint,origin);
        assert.equal(locked.face,2);
        assert(locked.states.every(state => state==="UNSPENT"));
        for (const secret of locked.secrets) {
            const [kind, lock] = JSON.parse(secret);
            assert.equal(kind,"P2PK");
            assert.equal(lock.data,bLock.spendingKey);
            assert.deepEqual(lock.tags,[]);
        }

        const aAfterSend = await call(a,"snapshot");
        await assert.rejects(call(a,"import",lockToken),/not locked exclusively/);
        assert.deepEqual(await call(a,"snapshot"),aAfterSend);
        assert.equal(swaps,1);
        await assert.rejects(call(a,"tryWrongWitness",lockToken),/did not accept/);
        assert.equal(refused,1);
        assert((await call(b,"inspect",lockToken)).states.every(state=>state==="UNSPENT"));

        assert.deepEqual(await call(b,"import",lockToken),{kind:"credited",sats:1});
        assert((await call(b,"inspect",lockToken)).states.every(state=>state==="SPENT"));
        await b.reload();
        await call(b,"open",bOwner,bPassphrase,false);
        assert.equal((await call(b,"snapshot")).balance,1);
        assert.deepEqual(await call(b,"import",lockToken),{kind:"duplicate",sats:0});
        assert.equal(swaps,3);
        await assert.rejects(call(a,"handoff",recovered.id),/used or has pending/);

        assert.deepEqual(await call(a,"review",2),{amount:2,fee:1});
        const bearerSend = await call(a,"confirm");
        assert.deepEqual(bearerSend,{kind:"ready",id:bearerSend.id});
        assert.equal(await call(a,"savedDirect",bearerSend.id),undefined);
        const bearer = await call(a,"handoff",bearerSend.id);
        const bare = await call(a,"inspect",bearer);
        assert.equal(bare.face,2);
        assert(bare.secrets.every(secret=>/^[a-f0-9]{64}$/i.test(secret)));
        assert.deepEqual(await call(b,"import",bearer),{kind:"credited",sats:1});
        assert.equal(accepted,4);
        console.log(JSON.stringify({isolated_vaults:2,locked_face_sat:2,sender_change_sat:5,recipient_net_sat:1,
            replay_credit_sat:0,wrong_recipient_rejected_by_wallet_and_mint:true,
            lost_response_recovered_after_reload:true,duplicate_send_submissions:0,bearer_regression_passed:true,
            destination_immutable_and_restored:true,ready_result_excludes_proofs:true}));
    } finally {
        await browser.close();
    }
}
run().catch(error => {
    console.error(error.message);
    process.exitCode=1;
});
