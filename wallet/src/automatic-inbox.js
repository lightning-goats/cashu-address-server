import {CasError} from "./cas.js";
import {importToken, recoverPending} from "./wallet.js";

const operationId = /^[a-f0-9]{8}-[a-f0-9]{4}-[1-8][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
// Two open tabs stay within the wallet ingress limit of 12 polls per minute.
const intervalMs = 11000;

export function startAutomaticInbox(session, config, access, {canClaim, onChange, onStatus}) {
    const lifecycle = new AbortController();
    const {signal} = lifecycle;
    const seen = new Set();
    let timer;
    let before;
    let expires = access.expires;

    function schedule(delay = intervalMs) {
        if (!signal.aborted) timer = setTimeout(run, delay);
    }

    async function run() {
        if (signal.aborted) return;
        if (Date.now() >= expires) {
            onStatus("The signed inbox session expired. Reopen the wallet to reconnect.");
            return;
        }
        if (!canClaim()) {
            schedule();
            return;
        }
        try {
            const {state} = await session.read();
            if (state.pending?.automatic) {
                const result = await recoverPending(session, config, signal);
                if (signal.aborted) return;
                onChange(result);
                schedule();
                return;
            }
            if (state.pending || state.restoreCheck) {
                schedule();
                return;
            }

            const page = await access.poll(before, signal);
            if (signal.aborted) return;
            if (!Array.isArray(page?.operations) || page.operations.length > 50 ||
                !page.operations.every(operation => operationId.test(operation)) ||
                (page.next_before != null && (!operationId.test(page.next_before) ||
                    page.next_before === before || !page.operations.includes(page.next_before)))) {
                throw new Error("Invalid receipt listing.");
            }
            if (Number.isSafeInteger(page.expires_in) && page.expires_in > 0 && page.expires_in <= 600) {
                expires = Date.now() + page.expires_in * 1000;
            }
            onStatus("Signed inbox sync is active.");
            for (const operation of page.operations) {
                if (signal.aborted) return;
                if (!canClaim()) break;
                if (seen.has(operation)) continue;
                let result;
                try {
                    const delivery = await access.export(operation, signal);
                    signal.throwIfAborted();
                    result = await importToken(session, config, delivery?.token, true, signal, true);
                } catch (error) {
                    if (error instanceof CasError && [404, 409].includes(error.status)) continue;
                    throw error;
                }
                if (signal.aborted) return;
                if (result.kind === "credited" || result.kind === "duplicate" || result.kind === "pending") {
                    seen.add(operation);
                    if (seen.size > 128) seen.delete(seen.values().next().value);
                    onChange(result);
                }
                if (result.kind === "pending") break;
            }
            if (canClaim()) before = page.next_before ?? undefined;
        } catch (error) {
            if (signal.aborted) return;
            if (error instanceof CasError && [401, 403].includes(error.status)) {
                onStatus("The signed inbox needs a new session. Reopen the wallet to reconnect.");
                return;
            }
            onStatus("Signed inbox sync is retrying.");
            if (error instanceof CasError && error.status === 429) {
                schedule(intervalMs * 2);
                return;
            }
        }
        schedule();
    }

    schedule();
    return () => {
        lifecycle.abort();
        clearTimeout(timer);
    };
}
