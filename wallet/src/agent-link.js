import {walletCall, connectReader, walletBinding} from "./agent-wallet.js";
import {AccessError} from "./agent-tools.js";

// Called by a local operator only after unlock. The endpoint is a fixed
// build-time allowlist entry. Pairing data never appears in the URL or vault.
export async function linkAgent({session, config, pairing, unlocked, onClose, onChange, Socket=WebSocket}) {
    const {principal,secret,bridge,version,expires} = pairing;
    if (!unlocked() || version !== 1 || !/^[0-9a-f]{64}$/.test(principal) ||
        !/^[0-9a-f]{64}$/.test(secret) || !Number.isSafeInteger(expires) ||
        expires <= Date.now() || expires > Date.now()+300000 || !config.agentBridge ||
        bridge !== config.agentBridge || !bridge.startsWith("wss://")) throw new AccessError("denied");

    const binding = await walletBinding((await session.read()).box);
    if (!unlocked() || pairing.walletBinding !== binding) throw new AccessError("denied");
    const socket = new Socket(bridge);
    let ready = false, opening = false, allowReturn = false, access, expiry;
    const open = () => unlocked() && socket.readyState === 1;
    const connected = () => ready && open() && Date.now() < access.expires;
    function close() {
        clearTimeout(expiry);
        ready = false;
        socket.close();
    }
    await new Promise((resolve,reject) => {
        const timer = setTimeout(() => {close();reject(new AccessError("unavailable"));},8000);
        socket.addEventListener("open",() => {
            if (!unlocked()) return close();
            socket.send(JSON.stringify({type:"link",principal,secret,walletBinding:binding}));
        });
        socket.addEventListener("close",() => {
            ready = false;
            clearTimeout(expiry);
            clearTimeout(timer);
            reject(new AccessError("unavailable"));
            onClose?.();
        });
        socket.addEventListener("error",close);
        socket.addEventListener("message",async ({data}) => {
            let message;
            try {
                if (typeof data !== "string" || data.length > 4096) return close();
                message = JSON.parse(data);
                if (!opening && message.type === "verified" && message.principal === principal &&
                    message.walletBinding === binding && open()) {
                    opening = true;
                    allowReturn = message.allowReturn === true;
                    // An invalid or consumed pairing must never modify the vault.
                    access = await connectReader(session,config,principal,open);
                    if (!open() || access.expires <= Date.now()) return close();
                    socket.send(JSON.stringify({type:"accept"}));
                    return;
                }
                if (!ready && access && message.type === "ready" && open()) {
                    expiry = setTimeout(close, Math.max(0,access.expires - Date.now()));
                    ready = true;
                    clearTimeout(timer);
                    resolve();
                    return;
                }
                if (!connected() || message.auth?.principal !== principal ||
                    typeof message.id !== "string" || message.id.length !== 36) return close();
                if (!allowReturn && ["prepare_payment","execute_payment"].includes(message.name)) {
                    throw new AccessError("denied");
                }
                const result = await walletCall({session,config,connected,link:access.link,auth:message.auth},
                    message.name,message.args);
                if (connected()) socket.send(JSON.stringify({id:message.id,result}));
            } catch (error) {
                if (!connected() || !message?.id) return close();
                socket.send(JSON.stringify({id:message.id,error:error instanceof AccessError ? error.message : "unavailable"}));
            } finally {
                if (["prepare_payment","execute_payment"].includes(message?.name)) onChange?.();
            }
        });
    });
    return {connected,close,principal,link:access.link,allowReturn};
}
