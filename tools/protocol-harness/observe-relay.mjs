// Observe frames on the browser's real WebSockets. This observer cannot
// answer subscriptions, publish events or manufacture a relay response.
import {strict as assert} from "node:assert";
import {createHash} from "node:crypto";
import {verifyEvent} from "nostr-tools/pure";

export function observeRelay({subscriptions,gifts,delivery,origin}) {
    const events=new Map();
    let invalid, connections=0;
    const attempt=fn=>frame=>{
        try { fn(frame); } catch (error) {
            // Report only the local check which failed. A frame can
            // include private content or correlation data.
            invalid ??= /observe-relay\.mjs:(\d+):/.exec(error.stack)?.[1] ?? "unknown";
        }
    };
    function attach(page,owner) {
        page.on("websocket",socket=>{
            if (new URL(socket.url()).href!==origin+"/") return;
            connections++;
            let sent,acknowledged=false;
            socket.on("close",()=>subscriptions.delete(socket));
            socket.on("framesent",attempt(({payload})=>{
                const [verb,value,filter]=JSON.parse(payload);
                if (verb==="REQ") {
                    assert.deepEqual(filter.kinds,[1059]);
                    assert.equal(filter["#p"].length,1);
                    subscriptions.set(socket,{id:value,key:filter["#p"][0]});
                } else if (verb==="CLOSE") {
                    if (subscriptions.get(socket)?.id===value) subscriptions.delete(socket);
                } else {
                    assert.equal(verb,"EVENT");
                    assert(value.kind===1059 && verifyEvent(value) && !sent);
                    const digest=createHash("sha256").update(payload).digest("hex");
                    const id=value.id;
                    if (!events.has(id)) events.set(id,{owner,digest,attempts:0,accepted:0,received:0});
                    sent=events.get(id);
                    assert(sent.owner===owner && sent.digest===digest);
                    sent.id=id;
                    sent.attempts++;
                    gifts.add(id);
                    delivery()?.record(value,payload);
                }
            }));
            socket.on("framereceived",attempt(({payload})=>{
                const [verb,id,value]=JSON.parse(payload);
                if (verb==="OK") {
                    assert(sent && !acknowledged && sent.id===id && value===true);
                    acknowledged=true;
                    sent.accepted++;
                } else if (verb==="EVENT") {
                    const sub=subscriptions.get(socket);
                    assert(sub && sub.id===id && value.kind===1059 && verifyEvent(value));
                    assert(value.tags.some(([tag,p])=>tag==="p" && p===sub.key));
                    const record=events.get(value.id);
                    assert(record && record.owner!==owner);
                    record.received++;
                } else {
                    assert(verb==="EOSE" && subscriptions.get(socket)?.id===id);
                }
            }));
        });
    }
    function check(expected,attempts) {
        if (invalid) console.error("Invalid relay frame at local check",invalid);
        assert(!invalid && connections>0);
        assert.equal(events.size,expected);
        let publications=0,received=0;
        for (const entry of events.values()) {
            assert(entry.attempts===entry.accepted && entry.received>0);
            publications+=entry.attempts;
            received+=entry.received;
        }
        assert.equal(publications,attempts);
        console.log("PASS browser WSS, unique gifts",events.size,"accepted publications",publications,
            "observed deliveries including replays",received);
    }
    return {attach,check};
}
