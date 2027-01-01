import {CasError} from "./cas.js";
import {importToken, recoverPending} from "./wallet.js";

const operationId = /^[a-f0-9]{8}-[a-f0-9]{4}-[1-8][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
// Allow for an OPTIONS request per POST in the shared 24/minute bucket.
// Idle tabs each poll once. A busy tab can use a second request for an
// export. Other tabs and devices may still require backoff.
const intervalMs = 11000;
const requestsPerTurn = 2;

export function startAutomaticInbox(session, config, access, {canClaim, onChange, onStatus}) {
    const lifecycle = new AbortController();
    const {signal} = lifecycle;
    const seen = new Set();
    let timer;
    let before;
    let page;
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
            if (signal.aborted) return;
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

            // Retain only unprocessed IDs and the server's cursor. If an
            // export is throttled, restarting at the top can keep hitting
            // the same spent receipts and never reach older payments.
            let budget = requestsPerTurn;
            if (!page) {
                const listing = await access.poll(before, signal);
                if (signal.aborted) return;
                const {operations, next_before:next, expires_in:ttl} = listing ?? {};
                if (!Array.isArray(operations) || operations.length > 50 ||
                    !operations.every(id => typeof id === "string" && operationId.test(id)) ||
                    new Set(operations).size !== operations.length ||
                    (next != null && (next === before || next !== operations.at(-1)))) {
                    throw new Error("Invalid receipt listing.");
                }
                if (Number.isSafeInteger(ttl) && ttl > 0 && ttl <= 600) {
                    expires = Date.now() + ttl * 1000;
                }
                page = {remaining:operations.filter(id => !seen.has(id)), next};
                budget--;
            }
            onStatus("Signed inbox sync is active.");
            while (page.remaining.length && budget > 0) {
                if (signal.aborted) return;
                if (!canClaim() || Date.now() >= expires) break;
                const operation = page.remaining[0];
                budget--;
                let result;
                try {
                    const delivery = await access.export(operation, signal);
                    signal.throwIfAborted();
                    result = await importToken(session, config, delivery?.token, true, signal, true);
                } catch (error) {
                    if (error instanceof CasError && [404, 409].includes(error.status)) {
                        // Revisit temporarily unavailable proofs next pass.
                        page.remaining.shift();
                        continue;
                    }
                    throw error;
                }
                if (signal.aborted) return;
                page.remaining.shift();
                if (result.kind === "credited" || result.kind === "duplicate" || result.kind === "pending") {
                    seen.add(operation);
                    if (seen.size > 128) seen.delete(seen.values().next().value);
                    onChange(result);
                }
                if (result.kind === "pending") break;
            }
            if (!page.remaining.length) {
                before = page.next ?? undefined;
                page = undefined;
            }
        } catch (error) {
            if (signal.aborted) return;
            if (error instanceof CasError && [401, 403].includes(error.status)) {
                onStatus("The signed inbox needs a new session. Reopen the wallet to reconnect.");
                return;
            }
            onStatus("Signed inbox sync is retrying.");
            // A throttled preflight can surface as a network failure.
            if (error instanceof CasError && [0, 429].includes(error.status)) {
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
