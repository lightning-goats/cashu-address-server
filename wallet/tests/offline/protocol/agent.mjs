// Private, request-bound authentication fixture. No MCP listener, published
// events or network calls. The client holds only its own disposable key.
import assert from "node:assert/strict";
import {finalizeEvent,verifyEvent} from "nostr-tools/pure";
import {execute,grant,now,sha} from "./account.mjs";

const digest = body => sha(new TextEncoder().encode(JSON.stringify(body)));

export async function signedCommand(challenge,secret,at=now()) {
    return finalizeEvent({kind:27235,created_at:at,content:"",
        tags:[["u",challenge.url],["method","POST"],["payload",await digest(challenge.body)]]},secret);
}

export function agentFixture(wallet,id) {
    const outstanding = new Map();
    async function prepare(method,params={}) {
        const session = wallet.session;
        const g = grant((await session.read()).state,id);
        assert(wallet.live && g.channel === "agent");
        const url = "https://agent.invalid/fixture?challenge="+crypto.randomUUID();
        // This test grant caps ALL use, including fees, at the amount
        // reserved for one invoice. The wallet checks the actual quote.
        const body = {id,wallet:wallet.config.owner,method,params,maximum:g.budget,
            expires:Math.min(now()+60,g.expires)};
        outstanding.set(url,{session,hash:await digest(body)});
        return {url,body};
    }
    async function submit(prepared,proof) {
        const {body,url} = structuredClone(prepared), event = structuredClone(proof);
        const saved = outstanding.get(url);
        assert(saved && outstanding.delete(url));
        assert(event.kind===27235 && event.content==="" && verifyEvent(event));
        assert(Number.isSafeInteger(event.created_at) && event.created_at<=now() &&
            now()-event.created_at<60 && body.expires>now());
        const hash = await digest(body);
        assert.equal(hash,saved.hash);
        assert.deepEqual(event.tags,[["u",url],["method","POST"],["payload",hash]]);
        const {session} = saved;
        const live = () => wallet.live && wallet.session===session;
        const g = grant((await session.read()).state,id);
        assert(live() && body.wallet===wallet.config.owner && g.channel==="agent" &&
            g.client===event.pubkey && body.id===id && g.budget===body.maximum);
        return execute(session,wallet.config,{id,channel:"agent",client:event.pubkey,
            event:event.id,method:body.method,params:body.params,expires:body.expires,live},wallet.rpc);
    }
    return {prepare,submit};
}
