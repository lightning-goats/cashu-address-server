import {linkAgent} from "./agent-link.js";
import {authorizeReturn, returnAllowance, revokeAgent} from "./agent-wallet.js";
import {findDirectRecipient} from "./direct-cashu.js";
import {lockFingerprint} from "./wallet.js";

// Owner-only controls. No method in the MCP router invokes these actions.
export function agentPanel({node,action,notice,render,context}) {
    let connection, reviewed, refresh;
    const address = node("agent-destination");
    const fingerprint = node("agent-fingerprint");
    const file = node("agent-file");

    function forgetReview() {
        reviewed = undefined;
        node("agent-grant").hidden = true;
        node("agent-summary").textContent = "";
    }

    function close() {
        clearTimeout(refresh);
        connection?.close();
        connection = undefined;
        file.value = address.value = fingerprint.value = "";
        forgetReview();
        node("agent-state").textContent = "Disconnected";
        node("agent-binding").textContent = "";
        node("agent-identity").open = false;
        node("agent-allowance").hidden = true;
        node("agent-panel").hidden = true;
    }

    function show(state,binding,box) {
        clearTimeout(refresh);
        node("agent-binding").textContent = binding;
        const access = state.agentAccess;
        const linked = connection?.connected() && access?.principal === connection.principal &&
            access.link === connection.link && access.expires > Date.now();
        const grant = access?.grant;
        const allowance = returnAllowance({state,box},linked && connection.allowReturn);
        node("agent-panel").hidden = false;
        node("agent-connect").hidden = Boolean(linked);
        node("agent-disconnect").hidden = !access;
        node("agent-revoke").hidden = !grant || grant.revoked;
        node("agent-allowance").hidden = !linked || !connection.allowReturn || Boolean(grant) || Boolean(state.pending) || state.restoreCheck === true;
        let permission = "Read only";
        if (["ready","reviewed"].includes(allowance)) {
            const deadline = grant.quote?.expires ?? grant.expires;
            permission = "1 sat allowed until " + new Date(deadline).toLocaleTimeString();
            // Update even on an idle page. Re-read the latest vault, never
            // retain decrypted wallet data in the timer callback.
            refresh = setTimeout(refreshPermission,Math.max(0,deadline - Date.now()));
        } else if (allowance === "used") permission = "Allowance used";
        else if (allowance === "reconcile") permission = "Read only. Resolve the pending operation.";
        else if (allowance === "stale_review" || allowance === "expired") {
            permission = "Read only. Review expired or wallet changed. Disconnect and pair again for a new local approval.";
        }
        node("agent-state").textContent = linked ? "Connected · " + permission : "Disconnected";
    }

    function refreshPermission() {
        if (!connection?.connected()) return;
        node("agent-state").textContent = "Checking permissions";
        void render().catch(() => { if (connection) node("agent-state").textContent = "Permission unavailable"; });
    }
    document.addEventListener("visibilitychange",() => { if (!document.hidden) refreshPermission(); });

    address.oninput = fingerprint.oninput = forgetReview;
    node("agent-connect").onclick = () => action(async () => {
        const {session,config} = context();
        const selected = file.files[0];
        file.value = "";
        if (!selected || selected.size > 2048) return notice("Choose the operator’s one-time pairing file.");
        const pairing = JSON.parse(await selected.text());
        if (pairing?.walletBinding !== node("agent-binding").textContent) {
            return notice("This file is for another wallet. No connection was made.");
        }
        connection?.close();
        const next = await linkAgent({session,config,pairing,
            unlocked:() => context().session === session,
            onClose:() => {
                if (context().session === session && !connection?.connected()) void render().catch(() => {});
            },
            onChange:() => { if (context().session === session) void render().catch(() => {}); },
        });
        if (context().session !== session) return next.close();
        connection = next;
        await render();
        notice("Wallet connected. Check current permissions in Settings.");
    });

    node("agent-review").onclick = () => action(async () => {
        forgetReview();
        const {config} = context();
        const target = await findDirectRecipient(address.value,config);
        if (!target || target.address !== address.value || await lockFingerprint(target.spendingKey) !== fingerprint.value) {
            return notice("The address or receiving key could not be verified.");
        }
        reviewed = target;
        node("agent-summary").textContent = `Direct Cashu to ${target.address} · debit 1 sat · credit 1 sat · fees 0 · single use`;
        node("agent-grant").hidden = false;
    });

    node("agent-grant").onclick = () => action(async () => {
        const {session,config} = context();
        const target = reviewed;
        forgetReview();
        if (!target || !connection?.connected() || !connection.allowReturn || target.address !== address.value ||
            await lockFingerprint(target.spendingKey) !== fingerprint.value) return;
        await authorizeReturn(session,config,connection.principal,target,Date.now()+300000);
        fingerprint.value = address.value = "";
        await render();
        notice("One payment allowed. You can revoke it here.");
    });

    for (const [name,disconnect] of [["agent-disconnect",true],["agent-revoke",false]]) {
        node(name).onclick = () => action(async () => {
            const {session} = context();
            // Drop the transport synchronously, even if the vault is busy.
            if (disconnect) close();
            const {state} = await session.read();
            await revokeAgent(session,state.agentAccess.principal,disconnect);
            forgetReview();
            await render();
            notice(disconnect ? "Agent access revoked." : "Spending revoked. Saved payments remain in history.");
        });
    }
    return {show,close};
}
