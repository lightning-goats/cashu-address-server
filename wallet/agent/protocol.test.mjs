import test from "node:test";
import assert from "node:assert/strict";
import {walletTools,validateCall,permitted} from "../src/agent-tools.js";
import {classifyInternal, eligibleProofs, requireFreeSwap} from "../src/internal-policy.js";
import {project} from "./bridge.mjs";
import {identity,privateServer} from "./mcp.mjs";

const id = "00000000-0000-4000-8000-000000000001";
const read = ["wallet:read"];
const scopes = [...read,"wallet:prepare","wallet:execute"];

test("all capabilities are explicit and neither access nor policy can be changed", () => {
    assert.equal(walletTools.length,7);
    assert.equal(walletTools.filter(tool => permitted(tool,read)).length,5);
    for (const tool of walletTools) {
        assert(!permitted(tool,[]));
        assert(!permitted(tool,scopes.slice(1)));
        assert.equal(tool.inputSchema.additionalProperties,false);
        assert.throws(()=>validateCall(tool.name,{wallet:id},scopes));
    }
    const request = {request_id:id,amount_sat:1,address:"receiver@example.invalid"};
    validateCall("prepare_payment",request,scopes);
    for (const extra of [{grant:true},{amount_sat:2},{amount_sat:"1"},{address:"receiver"},{request_id:id+" "},{fee:0}]) {
        assert.throws(()=>validateCall("prepare_payment",{...request,...extra},scopes));
    }
    assert.throws(()=>validateCall("execute_payment",{operation_id:id},read));
    validateCall("execute_payment",{operation_id:id},scopes);
    for (const name of ["set_access","grant","issue_invoice","withdraw","export","send_token"]) {
        assert.throws(()=>validateCall(name,{},scopes));
    }
});

test("outputs use a field whitelist and never forward raw wallet state", () => {
    const data = {status:"redeemed",method:"direct_cashu",operation_id:id,amount_sat:1,fee_sat:0};
    const args = {operation_id:id};
    assert.deepEqual(project("execute_payment",{...data,extra:"fixture"},args),data);
    assert.throws(()=>project("execute_payment",{...data,operation_id:"unknown"},args));
    assert.throws(()=>project("execute_payment",{...data,status:"sent"},args));
    assert.throws(()=>project("execute_payment",{...data,fee_sat:1},args));
    assert.throws(()=>project("execute_payment",{...data,amount_sat:2},args));
    assert.throws(()=>project("wallet_balance",{unit:"sat",spendable_sat:1,other_sat:0,reserved_sat:0,
        zero_rate_ready:false,pending_operation:false,pending_incoming_sat:0},{}));
    const received = {...data,direction:"received",status:"credited",at_ms:10};
    assert.deepEqual(project("wallet_receipt",{...received,extra:"fixture"},args),received);
    assert.throws(()=>project("wallet_receipt",{...received,direction:"sent"},args));
    for (const bad of [null,"","a".repeat(31),"f".repeat(33),"Z".repeat(32),["a".repeat(32)]]) {
        assert.throws(()=>project("wallet_receipt",{...received,receipt_reference:bad},args));
    }
    const expired = {method:"direct_cashu",unit:"sat",internal_only:true,maximum_fee_sat:0,
        remaining_sat:0,allowance:"stale_review"};
    assert.deepEqual(project("wallet_info",expired,{}),expired);
    assert.throws(()=>project("wallet_info",{...expired,remaining_sat:1},{}));
    assert.throws(()=>project("wallet_info",{...expired,allowance:"ready"},{}));
    assert.throws(()=>project("wallet_info",{...expired,allowance:"unknown"},{}));
});

test("a reader belongs to exactly one OAuth audience, client, issuer and subject", () => {
    const settings = {issuer:"https://issuer.invalid/",resource:"https://wallet.invalid/mcp",
        subject:"trial",clientId:"app",walletBinding:"a".repeat(64)};
    for (const key of Object.keys(settings)) {
        const different = key === "walletBinding" ? "f".repeat(64) : settings[key]+"-other";
        assert.notEqual(identity(settings),identity({...settings,[key]:different}));
    }
    assert.throws(()=>privateServer(settings,()=>{}));
    assert.throws(()=>privateServer({...settings,jwks:{keys:[{kty:"oct",alg:"HS256",kid:"demo"}]}},()=>{}));
    assert.throws(()=>privateServer({...settings,resource:"http://example.invalid/mcp"},()=>{}));
});

test("only explicit zero-fee inputs and one fresh zero-rate output can be used",async()=>{
    const free = {unit:"sat",active:true,id:"now",input_fee_ppk:0};
    const old = {...free,id:"old",active:false,input_fee_ppk:100};
    const retired = {...free,id:"retired",active:false};
    const mint = (...keysets)=>({mint:{getKeySets:async()=>({keysets})}});
    const proofs = [{id:"old"},{id:"retired"},{id:"now"},{id:"unknown"}];
    assert.deepEqual(await eligibleProofs(mint(free,old,retired),proofs),proofs.slice(1,3));
    for (const k of [old,{...free,input_fee_ppk:undefined},{...free,input_fee_ppk:"0"},{...free,unit:"usd"}]) {
        assert.deepEqual((await classifyInternal(mint(k),proofs)).eligible,[]);
        await assert.rejects(eligibleProofs(mint(k),proofs));
    }
    await assert.rejects(eligibleProofs(mint(free,free),proofs));
    await assert.rejects(eligibleProofs(mint(free,{...free,id:"also"}),proofs));
    await assert.rejects(eligibleProofs(mint(free),proofs,"wrong"));
    const plan = {fees:0,inputs:proofs.slice(2,3),keysetId:"now"};
    await requireFreeSwap(mint(free),plan);
    await assert.rejects(requireFreeSwap(mint(free),{...plan,fees:1}));
    await assert.rejects(requireFreeSwap(mint(free),{...plan,inputs:proofs}));
});
