// Real Streamable HTTP SDK client and TLS wallet link. The issuer uses only a
// disposable database. Relay loss, token issuer, identities and funds are fixtures.
import assert from "node:assert/strict";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {createServer} from "node:https";
import {SignJWT, generateKeyPair, exportJWK} from "jose";
import {WebSocket} from "ws";
import {authorizationFixture} from "./test-oauth.mjs";
import {privateServer,identity} from "./mcp.mjs";
import {privateBridge} from "./bridge.mjs";
import {linkAgent} from "../src/agent-link.js";
import {authorizeReturn, revokeAgent, walletBinding} from "../src/agent-wallet.js";
import {reviewCashuSend, confirmCashuSend, recoverCashuSend} from "../src/cashu-send.js";
import {findDirectRecipient} from "../src/direct-cashu.js";
import {deliverDirectCashu} from "../src/direct-delivery.js";
import {reviewSpend} from "../src/spend.js";
import {balance, receiveRequest, newWallet, reconcileRestored} from "../src/wallet.js";
import {restoreVault, withWalletWriter} from "../src/vault.js";

const read = "wallet:read", write = "wallet:read wallet:prepare wallet:execute";

export async function trial({localFetch,account,claim,rpc,snapshot,gifts,attempts,IDBFactory,configure,apps,sendFirst=false}) {
    assert(!sendFirst || apps);
    const stage = name => configure({stage:name});
    stage("private TLS setup");
    const tls = process.env.CAS_FIXTURE_TLS;
    const keys = {cert:readFileSync(tls+"/server.crt"),key:readFileSync(tls+"/server.key")};
    const server = createServer(keys);
    server.listen(0,"127.0.0.1");
    await once(server,"listening");
    const origin = "https://127.0.0.1:"+server.address().port;
    const {privateKey,publicKey} = await generateKeyPair("ES256");
    const guest = await account("second");
    const resource = origin+"/mcp", clientId = "fixture";
    const oauth = await authorizationFixture(keys,localFetch,resource,clientId,scope=>token(scope));
    const settings = {walletBinding:await walletBinding((await guest.session.read()).box),issuer:oauth.issuer,resource,clientId,
        subject:crypto.randomUUID(),walletOrigin:"https://wallet.example.org",allowReturn:true,
        browserOrigins:["https://approved.example.org"],
        jwks:{keys:[{...await exportJWK(publicKey),kid:"fixture",alg:"ES256",use:"sig"}]}};
    const principal = identity(settings);
    const bridge = privateBridge(settings);
    bridge.attach(privateServer(settings,bridge.call,server));
    class Socket extends WebSocket {
        constructor(url) { super(url,{origin:settings.walletOrigin}); }
    }
    const token = (scope,overrides={}) => new SignJWT({
        aud:settings.resource,iss:settings.issuer,sub:settings.subject,client_id:settings.clientId,
        scope,exp:Math.floor(Date.now()/1000)+1800,...overrides,
    }).setIssuedAt().setProtectedHeader({alg:"ES256",typ:"at+jwt",kid:"fixture"}).sign(privateKey);
    const clients = [];
    let link, companions;
    const boundedFetch = (url,options) => {
        assert.equal(new URL(url).origin,origin);
        return localFetch(url,{...options,redirect:"error"});
    };
    async function connect(scope) {
        const client = await oauth.connect(scope);
        clients.push(client);
        return client;
    }
    const call = async (client,name,args={},failure=false) => {
        const result = await client.callTool({name,arguments:args});
        // All tool output is a public projection of this dedicated wallet.
        assert(!/Bearer|cashuA|cashuB|secret|nsec1|preimage|invoice|transportKey|spendingKey|ciphertext|proofs|access_token/.test(JSON.stringify(result)));
        if (failure) {
            assert.equal(result.isError,true);
            return result.content[0].text;
        }
        assert(!result.isError);
        assert.deepEqual(result.structuredContent,JSON.parse(result.content[0].text));
        return result.structuredContent;
    };
    let linked = true;
    try {
        stage("discovery and authorization");
        const response = await boundedFetch(settings.resource,{method:"POST"});
        assert.equal(response.status,401);
        assert(response.headers.get("www-authenticate").includes("resource_metadata"));
        const metadata = await boundedFetch(origin+"/.well-known/oauth-protected-resource/mcp");
        assert.equal((await metadata.json()).resource,settings.resource);
        for (const changed of [{aud:origin},{iss:origin},{sub:"other"},{client_id:"foreign"},{exp:1}]) {
            const res = await boundedFetch(settings.resource,{method:"POST",headers:{Authorization:"Bearer "+await token(read,changed)}});
            assert.equal(res.status,401);
        }
        assert.equal((await boundedFetch(settings.resource,{method:"POST",headers:{Origin:"https://other.invalid"}})).status,403);
        assert.equal((await boundedFetch(settings.resource,{method:"POST",headers:{Authorization:"Bearer "+await token("wallet:execute")}})).status,403);
        const allowed = settings.browserOrigins[0];
        const preflight = await boundedFetch(settings.resource,{method:"OPTIONS",headers:{
            Origin:allowed, "Access-Control-Request-Method":"POST",
            "Access-Control-Request-Headers":"authorization,content-type,mcp-protocol-version"}});
        assert.equal(preflight.status,204);
        assert.equal(preflight.headers.get("access-control-allow-origin"),allowed);
        assert.equal(preflight.headers.get("access-control-allow-credentials"),null);
        const reader = await connect(read);
        assert.deepEqual((await reader.listTools()).tools.map(t => t.name).sort(),
            ["payment_status","wallet_balance","wallet_history","wallet_info","wallet_receipt"]);
        assert.equal(await call(reader,"wallet_balance",{},true),"unavailable");
        const sender = await account("first",await rpc({op:"fund",sats:1}));
        guest.config.agentBridge = "wss://"+server.address().address+":"+server.address().port+"/wallet-link";
        const attach = async () => {
            const pairing = bridge.createPairing();
            const session = guest.session;
            link = await linkAgent({session,config:guest.config,pairing,Socket,unlocked:()=>linked && guest.session===session});
            assert(link.connected());
            await assert.rejects(linkAgent({session,config:guest.config,pairing,Socket,unlocked:()=>true}));
        };
        const detach = async () => {
            link.close();
            for (let i=0;i<80;i++) {
                try { bridge.createPairing();return; } catch { await new Promise(resolve=>setTimeout(resolve,10)); }
            }
            throw new Error("Link did not close");
        };
        const unopened = (await guest.session.read()).box.revision;
        const pairing = bridge.createPairing();
        sender.config.agentBridge = guest.config.agentBridge;
        const other = await walletBinding((await sender.session.read()).box);
        for (const file of [pairing,{...pairing,walletBinding:other}]) {
            await assert.rejects(linkAgent({session:sender.session,config:sender.config,pairing:file,Socket,unlocked:()=>true}));
            assert.equal((await sender.state()).agentAccess,undefined);
        }
        const invalid = {...pairing,secret:"f".repeat(64)};
        await assert.rejects(linkAgent({session:guest.session,config:guest.config,pairing:invalid,Socket,unlocked:()=>true}));
        assert.equal((await guest.session.read()).box.revision,unopened);
        await attach();
        const get = () => call(reader,"wallet_balance");
        const funds = async (spendable,reserved) => {
            const value = await get();
            assert.deepEqual([value.spendable_sat,value.reserved_sat,value.pending_operation,
                value.pending_incoming_sat,value.other_sat,value.zero_rate_ready],
                [spendable,reserved,reserved>0,0,0,true]);
        };
        await funds(0,0);
        assert.equal((await call(reader,"wallet_info")).remaining_sat,0);
        const args = {request_id:crypto.randomUUID(),amount_sat:1,address:sender.address};
        await call(reader,"prepare_payment",args,true);
        console.log("PASS SDK discovery, real HTTPS and WSS, audience, subject, issuer, expiry, client, scopes, one-time pairing, read-only and disconnected denials");

        if (apps) {
            stage("two NWC grants on the same vault");
            companions = await apps(guest,sendFirst);
            await companions.balance(0);
        }
        stage("ordinary outbound address payment");
        const routeFor = async wallet => ({address:wallet.address,direct_request:receiveRequest(await wallet.state(),wallet.config)});
        const destination = await routeFor(guest);
        const home = await routeFor(sender);
        configure({directory:destination,relayMode:"accept"});
        const {mint,...outbound} = await findDirectRecipient(guest.address,sender.config);
        assert.equal(mint,sender.config.mint);
        const before = await snapshot();
        const outboundReview = await reviewCashuSend(sender.session,sender.config,1,outbound);
        assert.equal(outboundReview.pending.fees,0);
        assert.equal(outboundReview.recipientFee,0);
        await assert.rejects(reviewSpend(sender.session,sender.config,"invalid"),/internal/);
        for (const rateFault of ["missing","positive"]) {
            configure({rateFault});
            await assert.rejects(confirmCashuSend(sender.session,sender.config,outboundReview));
        }
        configure({rateFault:undefined});
        assert.deepEqual(before,await snapshot());
        const sent = await confirmCashuSend(sender.session,sender.config,outboundReview);
        assert.equal(sent.kind,"ready");
        await deliverDirectCashu(sender.session,sender.config,sent.id);
        assert.equal((await get()).spendable_sat,0);
        assert.deepEqual(await claim(guest),{kind:"credited",sats:1});
        assert.equal(balance(await sender.state()),0);
        await funds(1,0);
        for (const rateFault of ["missing","positive"]) {
            configure({rateFault});
            const held = await get();
            assert.deepEqual([held.spendable_sat,held.other_sat,held.zero_rate_ready],[0,1,false]);
        }
        configure({rateFault:undefined});
        const incoming = (await call(reader,"wallet_history")).entries;
        assert.equal(incoming.length,1);
        const receipt = await call(reader,"wallet_receipt",{operation_id:incoming[0].operation_id});
        assert.equal(receipt.status,"credited");
        assert.equal(receipt.amount_sat,1);
        assert.match(receipt.receipt_reference,/^[a-f0-9]{32}$/);
        assert.notEqual(receipt.operation_id,sent.id);
        assert.equal(receipt.receipt_reference,(await sender.state()).activity.at(-1).reference);
        await call(reader,"wallet_receipt",{operation_id:sent.id},true);
        await companions?.balance(1000);
        console.log("PASS ordinary Direct Cashu 1 -> 0 and 0 -> 1, zero receipt fee, wrong-wallet receipt denied");

        stage("separate consent after verified credit");
        const writer = await connect(write);
        oauth.verify();
        assert.equal((await writer.listTools()).tools.length,7);
        assert.equal((await reader.listTools()).tools.length,5);
        assert.equal((await call(writer,"wallet_info")).remaining_sat,0);
        const exec = (client,id,fail=false) => call(client,"execute_payment",{operation_id:id},fail);
        const status = id => call(reader,"payment_status",{operation_id:id});
        const review = (request=args,fail=false) => call(writer,"prepare_payment",request,fail);
        await review(args,true);
        await call(reader,"prepare_payment",args,true);
        await call(writer,"export_keys",{},true);
        await call(writer,"wallet_history",{owner:"other"},true);

        stage("private permission controls");
        configure({directory:home});
        const verified = await findDirectRecipient(sender.address,guest.config);
        const grant = () => authorizeReturn(guest.session,guest.config,principal,verified,Date.now()+240000);
        await grant();
        assert.equal((await call(writer,"wallet_info")).remaining_sat,1);
        await assert.rejects(grant());
        await review({...args,address:guest.address},true);
        await review({...args,amount_sat:2},true);
        await review({...args,fee_sat:1},true);
        await review({...args,amount_sat:"1"},true);
        await review({...args,external:true},true);
        const firstQuote = await review();
        const allowance = async (value,limit) => {
            const info = await call(writer,"wallet_info");
            assert.deepEqual([info.allowance,info.remaining_sat],[value,limit]);
        };
        await allowance("reviewed",1);
        assert.equal((await call(reader,"wallet_info")).allowance,"read_only");
        // An unrelated wallet revision invalidates even a still-live quote.
        await withWalletWriter(async () => {
            const {box,state} = await guest.session.read();
            await guest.session.commit(box,state);
        });
        await allowance("stale_review",0);
        await exec(writer,firstQuote.operation_id,true);
        await review(args,true);
        await review({...args,request_id:crypto.randomUUID()},true);
        await revokeAgent(guest.session,principal);
        await allowance("revoked",0);
        await exec(writer,firstQuote.operation_id,true);
        await review({...args,request_id:crypto.randomUUID()},true);
        await revokeAgent(guest.session,principal,true);
        await detach();
        await attach();
        await grant();
        const quote = await review();
        const id = quote.operation_id;
        assert.deepEqual(quote,await review());
        assert.equal(quote.address,sender.address);
        assert.deepEqual([quote.debit_sat,quote.expected_credit_sat,quote.fee_sat],[1,1,0]);
        await review({...args,request_id:crypto.randomUUID()},true);
        await exec(reader,id,true);
        await exec(writer,crypto.randomUUID(),true);
        const now = Date.now;
        try {
            Date.now = () => quote.expires_at_ms+1;
            await allowance("stale_review",0);
            await exec(writer,id,true);
            Date.now = () => quote.expires_at_ms+300000;
            await allowance("expired",0);
            await exec(writer,id,true);
        } finally { Date.now = now; }
        const atReview = await snapshot();
        configure({directory:{...home,direct_request:receiveRequest(newWallet(),sender.config)}});
        await exec(writer,id,true);
        configure({directory:home});
        assert.deepEqual(atReview,await snapshot());
        const stale = (await guest.session.read()).box;
        const clear = await guest.state();
        assert.equal(balance(clear),1);
        await detach();
        await rpc({op:"reopen"});
        await guest.reopen();
        await attach();
        assert.equal((await status(id)).status,"reviewed");
        console.log("PASS changed recipient, cap, route, method, replay, expiry and revocation; approved quote survives restart");

        stage("reserved under contention and interrupted swap");
        const {mint:ignored,...direct} = verified;
        const competing = await reviewCashuSend(guest.session,guest.config,1,direct);
        assert.notEqual(competing.pending.id,id);
        const winner = sendFirst ? competing.pending.id : id;
        const send = () => confirmCashuSend(guest.session,guest.config,competing);
        let contender,lockedBalance,guarded;
        configure({loseSwap:true,relayMode:"lost",async duringSwap() {
            lockedBalance = await get();
            if (companions) {
                guarded = companions.reserved(winner);
                await guarded;
            } else contender = assert.rejects(send());
        }});
        if (companions) {
            await companions.contend(send,()=>exec(writer,id,sendFirst),funds);
            // A swap transport interruption is intentionally recoverable.
            // Propagate any failed observation outside the transport too.
            assert.equal(await guarded,true);
        } else {
            assert.equal((await exec(writer,id)).status,"reserved");
            await contender;
        }
        assert.equal(lockedBalance.spendable_sat,0);
        assert.equal(lockedBalance.reserved_sat,1);
        assert.equal(lockedBalance.pending_operation,true);
        await funds(0,1);
        assert.equal((await status(winner)).status,"reserved");
        assert.equal((await call(writer,"wallet_info")).remaining_sat,0);
        if (sendFirst) {
            await allowance("stale_review",0);
            assert.equal(await exec(writer,id,true),"review_required");
        }
        await review({...args,request_id:crypto.randomUUID()},true);
        await detach();
        await rpc({op:"reopen"});
        await guest.reopen();
        await attach();
        stage("restore and lost delivery acknowledgment");
        await funds(0,1);
        assert.equal((await status(winner)).status,"reserved");
        await companions?.reopen(winner);
        let restored;
        if (sendFirst) {
            await allowance("stale_review",0);
            assert.equal(await exec(writer,id,true),"review_required");
            const original = await recoverCashuSend(guest.session,guest.config);
            assert.equal(original.kind,"ready");
            assert.equal(original.id,winner);
            await assert.rejects(deliverDirectCashu(guest.session,guest.config,winner));
            restored = await status(winner);
        } else {
            restored = await exec(writer,id);
            await allowance("used",0);
        }
        assert.equal(restored.status,"pending_delivery");
        assert.equal(gifts.size,2);
        configure({relayMode:"accept"});
        if (sendFirst) await deliverDirectCashu(guest.session,guest.config,winner);
        else assert.equal((await exec(writer,id)).status,"pending_collection");
        assert.equal((await status(winner)).status,"pending_collection");
        assert.equal(attempts.at(-1),attempts.at(-2));
        assert.equal((await get()).reserved_sat,0);
        assert.equal(balance(await sender.state()),0);
        assert.deepEqual(await claim(sender),{kind:"credited",sats:1});
        assert.notEqual(restored.receipt_reference,receipt.receipt_reference);
        assert.equal(restored.receipt_reference,(await sender.state()).activity.at(-1).reference);
        assert.equal((await status(winner)).status,"redeemed");
        if (sendFirst) assert.equal(await exec(writer,id,true),"review_required");
        else assert.equal((await exec(writer,id)).status,"redeemed");
        await exec(writer,crypto.randomUUID(),true);
        await review({...args,request_id:crypto.randomUUID()},true);
        await revokeAgent(guest.session,principal);
        await exec(writer,id,true);
        assert.equal((await status(winner)).status,"redeemed");
        await funds(0,0);
        assert.equal(balance(await sender.state()),1);
        assert.equal((await call(reader,"wallet_history")).entries.length,2);
        await companions?.balance(0);
        console.log(sendFirst ? "PASS ordinary Send won, MCP review stale, original manual return restored exactly once" :
            "PASS MCP one-use 1 sat return, competing Send denied, lost swap restored under same ID, identical delivery replay, status survives revocation");
        stage("post-revocation, stale backup, durable histories");
        await detach();
        await rpc({op:"reopen"});
        for (const user of [sender,guest]) {
            await user.reopen();
            const state = await user.state();
            assert.equal(state.pending,null);
            assert.equal(state.outbox.length,1);
            assert.equal(state.activity.length,2);
            assert.deepEqual(state.activity.map(e => e.direction).sort(),["received","sent"]);
            assert(state.activity.every(e => e.amount === 1 && e.fee === 0 && e.direct));
            assert.equal(new Set(state.activity.map(e=>e.operation)).size,2);
            assert.equal(balance(state),user===sender ? 1 : 0);
        }
        const live = globalThis.indexedDB;
        globalThis.indexedDB = new IDBFactory();
        try {
            const vault = await restoreVault(guest.config,guest.password,new Blob([JSON.stringify(stale)]));
            const restored = companions ? await companions.restoring(vault) : vault;
            assert.equal((await restored.read()).state.agentAccess,undefined);
            assert.deepEqual(await reconcileRestored(restored,guest.config),{kind:"checked",spent:1});
            assert.equal(balance((await restored.read()).state),0);
            await companions?.checkRestored(restored);
        } finally { globalThis.indexedDB=live; }
        await companions?.revoke();
        await attach();
        await exec(writer,id,true);
        linked = false;
        await call(reader,"wallet_balance",{},true);
        await detach();
        await call(reader,"wallet_info",{},true);
        const end = await snapshot();
        assert.equal(end.outstanding,1);
        assert.equal(end.fees,0);
        assert.equal(end.backing,1);
        assert.equal(end.swaps,4);
        assert.equal(end.restores,1);
        assert.deepEqual(end.calls,before.calls);
        assert.equal(gifts.size,2);
        console.log("PASS balances 1/0 -> 0/1 -> 1/0, two entries per wallet, no reservations, fees 0, 4 swaps, 1 restore, 2 gifts, unchanged backing and reserve calls");
    } finally {
        companions?.close();
        link?.close();
        await Promise.allSettled(clients.map(client => client.close()));
        oauth.close();
        server.closeAllConnections();
        server.close();
    }
}
