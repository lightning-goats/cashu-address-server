// Independent admission experiment for an invitation. The fixture has no
// authority over a real inbox. Only the schema-28 view comes from SQL source.
import assert from "node:assert/strict";
import {DatabaseSync} from "node:sqlite";
import {createHash,generateKeyPairSync,randomBytes,sign,verify} from "node:crypto";
import {readFileSync} from "node:fs";
import "fake-indexeddb/auto";
import {blindMessage,getEncodedToken,hasValidDleq} from "@cashu/cashu-ts";
import {generateSecretKey,getPublicKey,finalizeEvent,verifyEvent} from "nostr-tools/pure";
import {createVault,unlockVault} from "../../src/vault.js";
import {balance,importToken,newWallet,openMint,publicKey} from "../../src/wallet.js";
import {forSdk} from "../../src/amounts.js";
import {fixture,failure} from "./fixture.mjs";

const domain = "inbox.invalid", mint = "https://mint.invalid", name = "guest";
const cutoff = 110, now = () => Math.floor(Date.now()/1000);
const digest = text => createHash("sha256").update(text).digest("hex");
const key = generateSecretKey(), wrong = generateSecretKey();
const owner = getPublicKey(key), incumbent = getPublicKey(wrong);
const config = {owner,mint,multipleAccounts:true};
const wallet = newWallet(), password = crypto.randomUUID();
const witness = generateKeyPairSync("ed25519");
const challenge = new Set();
let stage = "start";
const {rpc,close} = fixture(process.argv[2],"invoice");
globalThis.fetch = async (url,{method,body}) => {
    assert.equal(url.origin,mint);
    return Response.json(await rpc({op:"http",method,path:url.pathname,body:body && JSON.parse(body)}));
};

// The route is captured at the pre-admission checkpoint. Rotation may add a
// newer route. Neither the route nor proof ownership implies original admission.
const originalRoute = {domain,name,owner,version:3,recipient:publicKey(wallet.spending)};
const checkpoint = [originalRoute];
const rotated = {...originalRoute,version:4,recipient:publicKey(newWallet().spending)};
const fields = ["operation","domain","name","owner","version","recipient","journal","admitted"];
function commitment(value) {
    return Buffer.from(JSON.stringify(["cas-offline-admission-test",...fields.map(k=>value[k])]));
}
function attest(terms) {
    return {terms, signature:sign(null,commitment(terms),witness.privateKey)};
}

function database() {
    const db = new DatabaseSync(":memory:");
    db.exec(`CREATE TABLE personal_payment(operation TEXT PRIMARY KEY, owner TEXT, domain TEXT, name TEXT,
        amount_msat INTEGER, created_at INTEGER, invoice TEXT, paid_at INTEGER, zap_event TEXT,
        delivery_admitted_at INTEGER, journal TEXT, version INTEGER, recipient TEXT);
        CREATE TABLE personal_issuance(operation TEXT PRIMARY KEY);
        CREATE TABLE manual_only(operation TEXT PRIMARY KEY, binding TEXT NOT NULL, conflict INTEGER NOT NULL DEFAULT 0, verified INTEGER NOT NULL DEFAULT 0);`);
    // Adjust the DDL spelling only. Keep the actual automatic admission expression.
    const source = readFileSync(new URL("../../../migrations/0028_automatic_inbox.sql",import.meta.url),"utf8");
    assert(source.includes("CREATE OR REPLACE VIEW owner_payment_inbox"));
    db.exec(source.replace("CREATE OR REPLACE VIEW","CREATE VIEW"));
    return db;
}
function replay(db,record,originalAdmission=null) {
    const p = record.journal;
    const row = [p.operation,p.owner,p.domain,p.name,p.amount,originalAdmission ?? 500,
        "test-invoice-recorded",record.paidAt,p.zap,originalAdmission,record.digest,p.version,p.recipient];
    assert.equal(record.digest,digest(JSON.stringify(p)));
    db.prepare("INSERT OR IGNORE INTO personal_payment VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)").run(...row);
    const saved = db.prepare("SELECT * FROM personal_payment WHERE operation=?").get(p.operation);
    assert.equal(saved.journal,record.digest);
    db.prepare("INSERT OR IGNORE INTO personal_issuance VALUES(?)").run(p.operation);
}
function automatic(db,operation) {
    return Boolean(db.prepare(`SELECT 1 FROM owner_payment_inbox
        WHERE operation=? AND domain=? AND owner=? AND name=? AND automatic_admitted_at>=?`)
        .get(operation,domain,owner,name,cutoff));
}

// Test-only restoration rule. Require independently verified evidence from
// the original admission. Never populate delivery_admitted_at in a restore.
function recover(db,record,seal,routes) {
    if (!seal) return false;
    const {terms,signature} = seal;
    if (Object.keys(terms).length !== fields.length || !fields.every(k=>Object.hasOwn(terms,k)) ||
        !verify(null,commitment(terms),witness.publicKey,signature)) return false;
    const p = record.journal;
    if (terms.operation !== p.operation) return false;
    // Never prefer the latest authentic account of a conflicting admission.
    // Unsigned changes were refused before this operation-level comparison.
    const binding = digest(commitment(terms));
    db.prepare(`INSERT INTO manual_only(operation,binding) VALUES(?,?)
        ON CONFLICT(operation) DO UPDATE SET conflict=1 WHERE binding<>excluded.binding`).run(p.operation,binding);
    const pinned = db.prepare("SELECT * FROM manual_only WHERE operation=?").get(p.operation);
    if (pinned.conflict || pinned.binding !== binding) return false;
    if (record.digest !== digest(JSON.stringify(p)) || terms.journal !== record.digest ||
        p.operation !== terms.operation || p.domain !== domain || p.owner !== owner || p.name !== name ||
        !Number.isSafeInteger(terms.admitted) || terms.admitted < cutoff || terms.admitted > record.paidAt ||
        !routes.some(route => Object.keys(originalRoute).every(k=>route[k] === terms[k] && p[k] === terms[k]))) {
        return false;
    }
    const row = db.prepare("SELECT * FROM personal_payment WHERE operation=?").get(p.operation);
    if (!row?.paid_at || row.delivery_admitted_at !== null || row.journal !== record.digest ||
        !Object.keys(originalRoute).every(k=>row[k] === terms[k])) return false;
    db.prepare("UPDATE manual_only SET verified=1 WHERE operation=? AND conflict=0").run(p.operation);
    return true;
}

function signedRead(path,body,secret=key,at=now()) {
    const nonce = randomBytes(32).toString("base64url");
    const url = "https://"+domain+"/api/v1/inbox"+path+"?challenge="+nonce;
    challenge.add(url);
    const event = finalizeEvent({kind:27235,content:"",created_at:at,
        tags:[["u",url],["method","POST"],["payload",digest(JSON.stringify(body))]]},secret);
    return {event,nonce};
}
function authorize(path,body,auth) {
    const e = structuredClone(auth.event);
    const url = "https://"+domain+"/api/v1/inbox"+path+"?challenge="+auth.nonce;
    assert(verifyEvent(e) && e.kind===27235 && !e.content && e.pubkey===owner);
    assert(e.created_at+120>=now() && e.created_at<=now()+15);
    assert.deepEqual(e.tags,[["u",url],["method","POST"],["payload",digest(JSON.stringify(body))]]);
    assert(challenge.delete(url));
}
function eligible(db,operation) {
    return Boolean(db.prepare(`SELECT 1 FROM personal_payment p JOIN personal_issuance i USING(operation)
        LEFT JOIN manual_only m USING(operation)
        WHERE p.operation=? AND p.owner=? AND p.name=? AND p.domain=? AND p.paid_at IS NOT NULL
        AND p.invoice IS NOT NULL AND (p.delivery_admitted_at>=? OR (m.conflict=0 AND m.verified=1))`)
        .get(operation,owner,name,domain,cutoff));
}
function list(db,auth) {
    authorize("",{},auth);
    return db.prepare("SELECT operation FROM personal_payment").all().map(row=>row.operation)
        .filter(operation=>eligible(db,operation));
}
async function manual(db,record,auth) {
    const {operation,recipient} = record.journal;
    authorize("/export",{operation},auth);
    assert(eligible(db,operation));
    const proofs = record.proofs;
    const outputs = proofs.map(proof=>{
        assert.equal(JSON.parse(proof.secret)[1].data,recipient);
        const point = blindMessage(new TextEncoder().encode(proof.secret), BigInt("0x"+proof.dleq.r));
        return [proof.id,proof.amount,point.B_.toHex(true)];
    });
    assert.equal(digest(JSON.stringify(outputs)),record.journal.plan);
    assert.equal(proofs.reduce((total,p)=>total+p.amount*1000,0),record.journal.amount);
    const stored = db.prepare("SELECT * FROM personal_payment WHERE operation=?").get(operation);
    assert.equal(stored.journal,digest(JSON.stringify(record.journal)));
    assert.equal(stored.amount_msat,record.journal.amount);
    assert(Object.keys(originalRoute).every(k=>stored[k]===record.journal[k]));
    const sdk = await openMint(mint);
    for (const proof of proofs) {
        const keyset = await sdk.keyChain.ensureKeysetKeys(proof.id);
        assert(hasValidDleq(forSdk(proof),keyset));
    }
    const status = await sdk.checkProofsStates(proofs);
    assert(status.length === proofs.length && status.every(item=>item.state==="UNSPENT"));
    return getEncodedToken({mint,unit:"sat",proofs:proofs.map(forSdk)});
}

async function issue(zap,amount) {
    const operation = crypto.randomUUID();
    const event = zap ? finalizeEvent({kind:9734,created_at:now(),content:"",
        tags:[["p",owner],["amount",String(amount*1000)],["relays","wss://relay.invalid"]]},wrong) : null;
    if (event) assert(verifyEvent(event));
    const hash = digest(event ? JSON.stringify(event) : "ordinary");
    const input = {id:operation,sats:amount,hash,recipient:originalRoute.recipient};
    const plan = await rpc({op:"plan",...input});
    // Synthetic journal projection. The separate test witness attests before
    // acceptance. A restored record may never generate its own witness.
    const journal = {...originalRoute,operation,amount:amount*1000,zap:event?.id ?? null,
        description:hash,plan};
    const record = {journal,digest:digest(JSON.stringify(journal))};
    const terms = {...originalRoute,operation,journal:record.digest,admitted:cutoff};
    const seal = attest(terms);
    const quote = await rpc({op:"make",...input});
    assert.equal(quote.description_hash,journal.description);
    await rpc({op:"accept",invoice:quote.invoice});
    assert.equal((await rpc({op:"accepted",invoice:quote.invoice})).payment_hash,quote.payment_hash);
    record.paidAt = 150; // Synthetic test ordering, distinct from the original admission.
    record.proofs = await rpc({op:"issue",id:operation});
    return {record,seal};
}

async function run() {
    let session = await createVault(config,password,wallet);
    const original = database();
    let total = 0;
    for (const [zap,amount] of [[false,1],[true,21]]) {
        stage = "original journal and issuance";
        const {record,seal} = await issue(zap,amount);
        const {operation} = record.journal;
        replay(original,record,cutoff);
        assert.equal(automatic(original,operation),!zap);
        assert(list(original,signedRead("",{})).includes(operation));
        const auth = () => signedRead("/export",{operation});
        const first = await manual(original,record,auth());

        stage = "checkpoint before admission";
        await rpc({op:"reopen"});
        record.proofs = await rpc({op:"issue",id:operation});
        const restore = database();
        replay(restore,record);
        replay(restore,record);
        assert(!automatic(restore,operation));
        // A historical invitation filter based on automatic eligibility
        // would also hide this receipt from its rightful manual recipient.
        assert.deepEqual(list(restore,signedRead("",{})),[]);
        await assert.rejects(manual(restore,record,auth()));
        const routes = [...checkpoint,rotated];
        stage = "provenance and historical route";
        assert(!recover(restore,record,null,routes));
        assert(!recover(restore,record,seal,[rotated]));
        for (const changes of [{domain:"wrong.invalid"},{name:"renamed"},{owner:incumbent},
            {operation:crypto.randomUUID()},{version:4},{recipient:rotated.recipient},
            {admitted:cutoff-1},{admitted:151},{journal:digest("unrelated")}]) {
            const terms = {...seal.terms,...changes};
            assert(!recover(restore,record,{...seal,terms},routes));
            const disputed = database();
            replay(disputed,record);
            assert(!recover(disputed,record,attest(terms),routes));
            assert(!eligible(disputed,operation));
            if (terms.operation === operation) {
                assert(!recover(disputed,record,seal,routes));
                assert(!eligible(disputed,operation));
            }
            disputed.close();
        }
        assert(!eligible(restore,operation));
        assert(recover(restore,record,seal,routes));
        assert(recover(restore,record,seal,routes));
        const conflicted = database();
        replay(conflicted,record);
        assert(recover(conflicted,record,seal,routes));
        assert(!recover(conflicted,record,attest({...seal.terms,admitted:cutoff+1}),routes));
        assert(!recover(conflicted,record,seal,routes));
        assert(!eligible(conflicted,operation));
        conflicted.close();
        assert(!automatic(restore,operation));
        assert.deepEqual(list(restore,signedRead("",{})),[operation]);
        assert.throws(()=>list(restore,signedRead("",{},wrong)));
        await assert.rejects(manual(restore,record,signedRead("/export",{operation},wrong)));
        await assert.rejects(manual(restore,record,signedRead("/export",{operation},key,now()-180)));
        await assert.rejects(manual(restore,record,signedRead("/export",{operation:crypto.randomUUID()})));
        const mixed = {...record,proofs:[{...record.proofs[0],amount:2*record.proofs[0].amount}]};
        await assert.rejects(manual(restore,mixed,auth()));
        const normal = globalThis.fetch;
        let injected = 0;
        globalThis.fetch = async (url,opts) => {
            const reply = await normal(url,opts);
            if (url.pathname !== "/v1/checkstate") return reply;
            const result = await reply.json();
            result.states[0].state = "PENDING";
            injected++;
            return Response.json(result);
        };
        await assert.rejects(manual(restore,record,auth()));
        assert.equal(injected,1);
        globalThis.fetch = normal;
        const request = auth();
        const token = await manual(restore,record,request);
        await assert.rejects(manual(restore,record,request));
        assert.equal(token,first);

        stage = "wallet collection and replay";
        assert.deepEqual(await importToken(session,config,token,true),{kind:"credited",sats:amount});
        await rpc({op:"reopen"});
        session = await unlockVault(config,password);
        assert.deepEqual(await importToken(session,config,first,true),{kind:"duplicate",sats:0});
        await assert.rejects(manual(restore,record,auth()));
        await assert.rejects(manual(original,record,auth()));
        assert(!automatic(restore,operation));
        total += amount;
        assert.equal(balance((await session.read()).state),total);
        const snapshot = await rpc({op:"snapshot"});
        assert.equal(snapshot.outstanding,total);
        assert.equal(snapshot.calls.issued,zap ? 2 : 1);
        restore.close();
        console.log("PASS",zap ? "zap" : "ordinary",
            "missing witness held, bound manual recovery, identical proofs, no automatic replay or second credit");
    }
    original.close();
}
try { await run(); }
catch (error) { failure(stage,error); }
finally { await close().catch(e=>failure("close",e)); }
