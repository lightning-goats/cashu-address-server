// Additional isolated transport for the public NIP-47 reference test.
import assert from "node:assert/strict";
import {once,on} from "node:events";
import {readFileSync} from "node:fs";
import {connect} from "node:tls";
import {verifyEvent} from "nostr-tools/pure";
import {relayEdge} from "../../../../tools/protocol-harness/relay-edge.mjs";
import {Local,secureTransport,uri} from "./relay.mjs";

// Use a second subscription to confirm publication without delivering
// a reply to the caller. Never decrypt or persist the observer's copy.
async function leaveUnread(wire,event,author) {
    const watcher = new Local(uri);
    const signal = AbortSignal.timeout(12000);
    try {
        await once(watcher,"open",{signal});
        const sub = "observe";
        const filter = {kinds:[23195],authors:[author],"#p":[event.pubkey],"#e":[event.id]};
        watcher.send(JSON.stringify(["REQ",sub,filter]));
        const [start] = await once(watcher,"message",{signal});
        assert.deepEqual(JSON.parse(start),["EOSE",sub]);
        wire.send(JSON.stringify(["EVENT",event]));
        const [next] = await once(watcher,"message",{signal});
        const [verb,id,reply] = JSON.parse(next);
        assert(verb === "EVENT" && id === sub);
        assert(reply.kind === 23195 && reply.pubkey === author && verifyEvent(reply));
        assert.deepEqual(reply.tags,[["p",event.pubkey],["e",event.id],["encryption","nip44_v2"]]);
        console.log("PASS signed encrypted reply observed independently, caller had no subscription");
    } finally {
        watcher.close();
    }
}

async function refused(wire,event) {
    const signal = AbortSignal.timeout(5000);
    wire.send(JSON.stringify(["EVENT",event]));
    for await (const [frame] of on(wire,"message",{signal})) {
        const [verb,id,ok] = JSON.parse(frame);
        if (verb !== "OK" || id !== event.id) continue;
        assert.equal(ok,false);
        console.log("PASS modified request refused by separate relay");
        return;
    }
    assert.fail("no relay verdict");
}

export async function loopback() {
    const servername = new URL(uri).hostname;
    const ca = readFileSync("server.crt");
    const edge = await relayEdge(servername);
    try {
        const [host,port] = edge.authority.split(":");
        assert.equal(host,"127.0.0.1");
        secureTransport(()=>()=>connect({
            host,port:Number(port),ca,servername,rejectUnauthorized:true,minVersion:"TLSv1.3",
        }));
        return {...edge,leaveUnread,refused};
    } catch (error) {
        await edge.close();
        throw error;
    }
}
