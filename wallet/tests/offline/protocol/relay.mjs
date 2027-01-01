// Socket-free, in-process test relay with actual WebSocket framing.
import {createHash} from "node:crypto";
import {Duplex,PassThrough} from "node:stream";
import {createRequire} from "node:module";
import {matchFilter,verifyEvent} from "nostr-tools";

const WS = createRequire(import.meta.url)("ws");
export const uri = "wss://relay.invalid";
const clients = new Map();
export const stored = new Map();
export const metrics = {routed:0, rejected:0, dropped:0, deliveries:0};
let nextGift;
export const gifts = new Map();
export function faultNextGift(mode) {
    if (nextGift || !["refuse","lost"].includes(mode)) throw new Error("unexpected gift mode");
    nextGift = mode;
}
let drop = false;
export function loseNextReply() { drop = true; }

function register(server) {
    clients.set(server,new Map());
    server.on("message",raw => {
        const [verb,id,filter] = JSON.parse(raw);
        const send = (...frame) => server.send(JSON.stringify(frame));
        if (verb === "REQ") {
            clients.get(server).set(id,filter);
            for (const event of stored.values()) if (matchFilter(filter,event)) send("EVENT",id,event);
            send("EOSE",id);
        } else if (verb === "CLOSE") {
            clients.get(server).delete(id);
        } else if (verb === "EVENT") {
            const event = id;
            if (!verifyEvent(event)) {
                metrics.rejected++;
                return send("OK",event.id,false,"invalid signature");
            }
            if (event.kind === 1059) {
                const fault = nextGift;
                nextGift = null;
                const frame = createHash("sha256").update(raw).digest("hex");
                const first = gifts.get(event.id) ?? {frame,attempts:0};
                if (first.frame !== frame) throw new Error("gift bytes changed");
                first.attempts++;
                gifts.set(event.id,first);
                if (fault === "refuse") return send("OK",event.id,false,"fixture refusal");
                stored.set(event.id,event);
                if (fault === "lost") return server.close();
            }
            if (event.kind === 13194) stored.set(event.pubkey,event);
            if (event.kind === 9735) {
                metrics.deliveries++;
                stored.set(event.id,event);
            }
            send("OK",event.id,true,"");
            if (event.kind === 23195 && drop) {
                drop = false;
                metrics.dropped++;
                return;
            }
            for (const [out,subscriptions] of clients) {
                for (const [sub,wanted] of subscriptions) {
                    if (out.readyState === 1 && matchFilter(wanted,event)) {
                        metrics.routed++;
                        out.send(JSON.stringify(["EVENT",sub,event]));
                    }
                }
            }
        }
    });
    server.on("close",()=>clients.delete(server));
}

function attach(client,server) {
    register(server);
    const a = new PassThrough(), b = new PassThrough();
    const options = {allowSynchronousEvents:false,maxPayload:256*1024,skipUTF8Validation:false};
    client._isServer = false;
    server.setSocket(Duplex.from({readable:a,writable:b}),Buffer.alloc(0),options);
    client.setSocket(Duplex.from({readable:b,writable:a}),Buffer.alloc(0),options);
}

// Only the isolated TLS driver supplies a connection. Never dial the URL.
let transport;
export function secureTransport(create) {
    if (clients.size || transport) throw new Error("relay already in use");
    transport = create(register);
    if (typeof transport !== "function") throw new Error("missing test transport");
}

export class Local extends WS {
    constructor(url) {
        if (new URL(url).href !== uri+"/") throw new Error("offline connections only");
        if (transport) {
            super(uri,{
                createConnection:transport,
                followRedirects:false,
                maxPayload:256*1024,
                lookup() { throw new Error("DNS is forbidden"); },
            });
            return;
        }
        super(null,undefined,{});
        this._url = uri;
        queueMicrotask(()=>attach(this,new WS(null,undefined,{})));
    }
}
