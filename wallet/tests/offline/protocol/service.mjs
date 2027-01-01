import {once} from "node:events";
import {hex} from "@scure/base";
import {finalizeEvent,verifyEvent} from "nostr-tools/pure";
import {v2} from "nostr-tools/nip44";
import {execute, grant, now, Refusal} from "./account.mjs";
import {Local, uri} from "./relay.mjs";

export function pairingUri(pair) {
    return "nostr+walletconnect://"+pair.id+"?relay="+encodeURIComponent(uri)+"&secret="+hex.encode(pair.secret);
}
const encryption = ["encryption","nip44_v2"];
const reasons = {
    PAYMENT_FAILED:"Invoice expired",
    INTERNAL:"Check the original payment before proceeding",
    OTHER:"Unsupported or invalid invoice terms",
    NOT_IMPLEMENTED:"Unsupported method or parameter",
    RESTRICTED:"Not permitted on this connection",
    UNAUTHORIZED:"Unavailable connection",
    NOT_FOUND:"No matching transaction",
    QUOTA_EXCEEDED:"Maximum debit exceeds this budget",
    INSUFFICIENT_BALANCE:"Balance does not cover the payment and fees",
    UNSUPPORTED_ENCRYPTION:"NIP-44 v2 required",
};
function sign(g,kind,tags,content) {
    return finalizeEvent({kind,tags,created_at:now(),content},hex.decode(g.server));
}

async function current(wallet,id) {
    const session = wallet.session;
    if (!wallet.live || !session) return;
    const {state} = await session.read();
    if (state.restoreCheck || !wallet.live || session !== wallet.session) return;
    try {
        const g = grant(state,id);
        if (g.channel === "app") return g;
    } catch (e) {
        if (!(e instanceof Refusal)) throw e;
    }
}

export async function info(wallet,id) {
    const g = await current(wallet,id);
    if (!g) return;
    const tags = [encryption];
    if (g.methods.includes("list_transactions")) tags.push(["extensions","05"]);
    return sign(g,13194,tags,g.methods.join(" "));
}

export async function response(wallet,id,raw) {
    const session = wallet.session;
    const event = structuredClone(raw);
    const g = await current(wallet,id);
    if (!g || event?.kind !== 23194 || event.pubkey !== g.client ||
        !Number.isSafeInteger(event.created_at) || Math.abs(now()-event.created_at) > 90 ||
        typeof event.content !== "string" || event.content.length > 24000 || !verifyEvent(event)) return;
    const tags = key => event.tags.filter(item => item[0] === key);
    const p = tags("p"), expiry = tags("expiration"), enc = tags("encryption");
    if (p.length !== 1 || p[0][1] !== id || expiry.length > 1 || enc.length > 1) return;
    if (expiry.length && (expiry[0].length !== 2 || !/^[0-9]{1,12}$/.test(expiry[0][1]))) return;
    const expires = expiry.length ? Number(expiry[0][1]) : event.created_at+91;
    if (now() >= expires) return;
    const key = v2.utils.getConversationKey(hex.decode(g.server),event.pubkey);
    let method = "unknown", result = null, error = null;
    try {
        if (enc[0]?.length !== 2 || enc[0][1] !== encryption[1]) throw new Refusal("UNSUPPORTED_ENCRYPTION");
        let command;
        try { command = JSON.parse(v2.decrypt(event.content,key)); } catch { return; }
        if (!command || typeof command.method !== "string" || !/^[a-z0-9_]{1,64}$/.test(command.method)) return;
        method = command.method;
        const call = {id, client:event.pubkey, channel:"app", method, params:command.params,
            event:event.id,expires,live:() => wallet.live && wallet.session === session};
        result = await execute(session,wallet.config,call,wallet.rpc);
    } catch (failure) {
        const code = failure instanceof Refusal ? failure.code : "INTERNAL";
        error = {code,message:reasons[code]};
    }
    if (!await current(wallet,id) || wallet.session !== session || now() >= expires) return;
    const content = v2.encrypt(JSON.stringify({result_type:method,result,error}),key);
    return sign(g,23195,[["p",g.client],["e",event.id],encryption],content);
}

export async function listen(wallet,id) {
    const status = await info(wallet,id);
    if (!status) throw new Error("no grant");
    const wire = new Local(uri);
    await once(wire,"open");
    const publish = event => wire.send(JSON.stringify(["EVENT",event]));
    let pending = Promise.resolve();
    wire.on("message",raw => {
        const [type,sub,request] = JSON.parse(raw);
        if (type !== "EVENT" || sub !== "service") return;
        pending = pending.then(async () => {
            const event = await response(wallet,id,request);
            if (event && wire.readyState === 1) publish(event);
        }).catch(() => { wallet.errors++; });
    });
    publish(status);
    wire.send(JSON.stringify(["REQ","service",{kinds:[23194],"#p":[id]}]));
    return {wire, flush:async () => pending};
}
