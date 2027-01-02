// An independent wire client. All correlation checks happen before use.
import assert from "node:assert/strict";
import {once} from "node:events";
import {hex} from "@scure/base";
import {finalizeEvent,getPublicKey,verifyEvent} from "nostr-tools/pure";
import {v2} from "nostr-tools/nip44";

export async function connect(connection,Socket=WebSocket) {
    const url = new URL(connection);
    assert.equal(url.protocol,"nostr+walletconnect:");
    const secret = hex.decode(url.searchParams.get("secret")), client = getPublicKey(secret);
    const target = url.hostname;
    const key = v2.utils.getConversationKey(secret,target);
    const wire = new Socket(url.searchParams.get("relay"));
    await once(wire,"open");
    let serial = 0;
    function query(filter,callback,ms=12000) {
        const sub = "client-"+ ++serial;
        return new Promise((resolve,reject) => {
            function finish(event) {
                clearTimeout(timer);
                wire.off("message",receive);
                wire.send(JSON.stringify(["CLOSE",sub]));
                if (!event && !ms) resolve(null);
                else if (!event) reject(new Error("missing response"));
                else resolve(event);
            }
            function receive(raw) {
                const [verb,id,event] = JSON.parse(raw);
                if (verb === "EVENT" && id === sub) finish(event);
            }
            const timer = setTimeout(()=>finish(null),ms || 180);
            wire.on("message",receive);
            wire.send(JSON.stringify(["REQ",sub,filter]));
            callback?.();
        });
    }
    const advertised = await query({kinds:[13194],authors:[target]});
    assert(verifyEvent(advertised) && advertised.pubkey === target && advertised.kind === 13194);
    assert(advertised.tags.some(([tag,value])=>tag === "encryption" && value === "nip44_v2"));
    const base = [["p",target],["encryption","nip44_v2"]];
    function request(method,params={},tags=base) {
        return finalizeEvent({kind:23194,created_at:Math.floor(Date.now()/1000),tags,
            content:v2.encrypt(JSON.stringify({method,params}),key)},secret);
    }
    async function send(event,ignore=false) {
        const reply = await query({kinds:[23195],authors:[target],"#p":[client],"#e":[event.id]},
            () => wire.send(JSON.stringify(["EVENT",event])),ignore ? 0 : undefined);
        if (!reply && ignore) return null;
        assert(verifyEvent(reply) && reply.pubkey === target && reply.kind === 23195);
        assert.deepEqual(reply.tags,[["p",client],["e",event.id],["encryption","nip44_v2"]]);
        const body = JSON.parse(v2.decrypt(reply.content,key));
        if (body.error) {
            assert(body.error.message && body.error.code);
            assert.equal(body.result,null);
        } else assert.equal(body.error,null);
        return body;
    }
    return {request,send,wire,advertised,call:(...args)=>send(request(...args))};
}
