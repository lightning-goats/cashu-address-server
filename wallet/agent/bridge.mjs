// One OAuth principal -> one explicitly linked, unlocked wallet. A local
// operator transfers the short-lived pairing file outside the MCP channel.
import {randomBytes, randomUUID, timingSafeEqual} from "node:crypto";
import {WebSocketServer, WebSocket} from "ws";
import {identity} from "./mcp.mjs";
import {AccessError} from "../src/agent-tools.js";

const deadline = 45_000;
const unavailable = () => new AccessError("unavailable");
const validId = v => typeof v === "string" && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(v);
const validNumber = value => Number.isSafeInteger(value) && value >= 0;
const stages = new Set(["reserved","redeemed","pending_collection","pending_delivery","reconcile"]);

// Retain an explicit response allowlist at both ends of the private link.
export function project(name,data,args) {
    const check = condition => { if (!condition) throw unavailable(); };
    function reference(e) {
        if (e.receipt_reference === undefined) return {};
        check(typeof e.receipt_reference === "string" && /^[0-9a-f]{32}$/.test(e.receipt_reference));
        return {receipt_reference:e.receipt_reference};
    }
    function entry(e) {
        check(validId(e.operation_id) && ["sent","received"].includes(e.direction) &&
            validNumber(e.amount_sat) && validNumber(e.fee_sat) && validNumber(e.at_ms) &&
            e.method === "direct_cashu");
        return {operation_id:e.operation_id, amount_sat:e.amount_sat,fee_sat:e.fee_sat,
            direction:e.direction,at_ms:e.at_ms,method:"direct_cashu",...reference(e)};
    }
    if (name === "wallet_info") {
        check(data.method === "direct_cashu" && data.unit === "sat" && data.internal_only === true && data.maximum_fee_sat === 0 &&
            ["ready","reviewed","read_only","used","revoked","expired","stale_review","reconcile"].includes(data.allowance) &&
            data.remaining_sat === (["ready","reviewed"].includes(data.allowance) ? 1 : 0));
        return {unit:"sat",method:"direct_cashu",internal_only:true,maximum_fee_sat:0,
            remaining_sat:data.remaining_sat,allowance:data.allowance};
    }
    if (name === "wallet_balance") {
        const fields = ["spendable_sat","pending_incoming_sat","reserved_sat","other_sat"];
        check(fields.every(k => validNumber(data[k])) && typeof data.pending_operation === "boolean");
        check(typeof data.zero_rate_ready === "boolean" && (data.zero_rate_ready || data.spendable_sat === 0));
        return {...Object.fromEntries(fields.map(k => [k,data[k]])),pending_operation:data.pending_operation,
            zero_rate_ready:data.zero_rate_ready,unit:"sat"};
    }
    if (name === "wallet_history") {
        check(Array.isArray(data.entries) && data.entries.length <= 20);
        return {entries:data.entries.map(entry)};
    }
    if (name === "wallet_receipt") {
        check(data.operation_id === args.operation_id && data.direction === "received" && data.status === "credited");
        return {...entry(data),status:"credited"};
    }
    check(validId(data.operation_id) && data.method === "direct_cashu");
    if (name === "prepare_payment") {
        check(data.status === "reviewed" && data.address === args.address && data.amount_sat === 1 &&
            data.expected_credit_sat === 1 && data.debit_sat === 1 && data.fee_sat === 0 && validNumber(data.expires_at_ms));
        return {operation_id:data.operation_id,method:"direct_cashu",address:data.address,
            amount_sat:1,expected_credit_sat:1,debit_sat:1,fee_sat:0,status:"reviewed",expires_at_ms:data.expires_at_ms};
    }
    check((name === "payment_status" || name === "execute_payment") && data.operation_id === args.operation_id);
    check(stages.has(data.status) || (name === "payment_status" && data.status === "reviewed"));
    check(validNumber(data.amount_sat) && validNumber(data.fee_sat));
    if (name === "execute_payment") check(data.amount_sat === 1 && data.fee_sat === 0);
    return {operation_id:data.operation_id,method:"direct_cashu",amount_sat:data.amount_sat,
        fee_sat:data.fee_sat,status:data.status,...reference(data)};
}

export function privateBridge(settings) {
    const resource = new URL(settings.resource);
    const principal = identity(settings);
    if (new URL(settings.walletOrigin).origin !== settings.walletOrigin ||
        !settings.walletOrigin.startsWith("https://")) throw new Error("Expected a secure wallet origin.");
    const wss = new WebSocketServer({noServer:true,perMessageDeflate:false,maxPayload:16384});
    let socket, pairing, active = false;
    const jobs = new Map();

    function createPairing() {
        if (socket) throw new Error("Disconnect the previous wallet first.");
        pairing = {secret:randomBytes(32).toString("hex"),expires:Date.now()+300000};
        return {...pairing,principal,walletBinding:settings.walletBinding,version:1,bridge:"wss://"+resource.host+"/wallet-link"};
    }

    function attach(server) {
        server.on("upgrade",(req,stream,head) => {
            if (req.url !== "/wallet-link" || req.headers.host !== resource.host ||
                req.headers.origin !== settings.walletOrigin || !pairing || Date.now() >= pairing.expires ||
                socket || wss.clients.size >= 4) {
                stream.destroy();
                return;
            }
            wss.handleUpgrade(req,stream,head,peer => {
                const timer = setTimeout(() => peer.terminate(),5000);
                peer.on("error",() => peer.terminate());
                peer.on("close",() => {
                    clearTimeout(timer);
                    if (socket !== peer) return;
                    active = false;
                    socket = undefined;
                    for (const job of jobs.values()) job.reject(unavailable());
                    jobs.clear();
                });
                peer.on("message",(payload,binary) => {
                    try {
                        if (binary) throw unavailable();
                        const message = JSON.parse(payload.toString());
                        if (socket !== peer) {
                            if (socket || !pairing || pairing.expires <= Date.now() || message.type !== "link" ||
                                message.principal !== principal || message.walletBinding !== settings.walletBinding ||
                                typeof message.secret !== "string" || !/^[0-9a-f]{64}$/.test(message.secret) ||
                                !timingSafeEqual(Buffer.from(message.secret,"hex"),Buffer.from(pairing.secret,"hex"))) {
                                throw unavailable();
                            }
                            pairing = undefined;
                            socket = peer;
                            peer.send(JSON.stringify({type:"verified",principal,walletBinding:settings.walletBinding,
                                allowReturn:settings.allowReturn === true}));
                            return;
                        }
                        if (!active) {
                            if (message.type !== "accept") throw unavailable();
                            clearTimeout(timer);
                            active = true;
                            peer.send(JSON.stringify({type:"ready"}));
                            return;
                        }
                        const job = jobs.get(message.id);
                        if (!job) return;
                        jobs.delete(message.id);
                        if (message.error) job.reject(new AccessError(message.error));
                        else job.resolve(message.result);
                    } catch { peer.terminate(); }
                });
            });
        });
        server.once("close",() => {
            for (const peer of wss.clients) peer.terminate();
            wss.close();
        });
    }

    async function call({auth,name,args}) {
        if (auth.principal !== principal || Date.now() >= auth.expires ||
            !active || socket?.readyState !== WebSocket.OPEN || jobs.size >= 8) throw unavailable();
        const id = randomUUID();
        let timer;
        try {
            const result = await new Promise((resolve,reject) => {
                jobs.set(id,{resolve,reject});
                timer = setTimeout(() => reject(unavailable()),deadline);
                socket.send(JSON.stringify({id,auth,name,args}));
            });
            return project(name,result,args);
        } finally {
            clearTimeout(timer);
            jobs.delete(id);
        }
    }

    return {attach,call,createPairing};
}
