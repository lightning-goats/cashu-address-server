import {hex} from "@scure/base";
import {parseInvoice, SpendError} from "./spend.js";

const responseLimit = 160 * 1024;
const domainName = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function publicHost(hostname) {
    return hostname.length <= 253 && domainName.test(hostname) &&
        !/\.(?:localhost|local|lan|internal|home|arpa|onion)$/.test(hostname);
}

function httpsEndpoint(value) {
    const url = new URL(value);
    if (url.href.length > 2048 || url.protocol !== "https:" || url.port ||
        url.username || url.password || url.hash || !publicHost(url.hostname)) {
        throw new SpendError("The address returned an unsupported HTTPS callback. Ask for a BOLT11 invoice.");
    }
    return url;
}

export async function readAddressJson(url, stage, {allowMissing = false} = {}) {
    let response;
    try {
        response = await fetch(url, {
            method:"GET", mode:"cors", credentials:"omit", redirect:"manual",
            cache:"no-store", referrerPolicy:"no-referrer", signal:AbortSignal.timeout(8000),
        });
    } catch {
        throw new SpendError(`Could not reach the Lightning Address ${stage}. It may block browser access (CORS). Ask for a BOLT11 invoice.`);
    }
    if (response.type === "opaqueredirect" || (response.status >= 300 && response.status < 400)) {
        throw new SpendError(`The Lightning Address ${stage} redirected. Ask for a direct address or BOLT11 invoice.`);
    }
    if (response.status === 404 && allowMissing) {
        await response.body?.cancel();
        return undefined;
    }
    if (!response.ok) throw new SpendError(`The Lightning Address ${stage} returned HTTP ${response.status}. Ask for a BOLT11 invoice.`);
    if (!response.body || Number(response.headers.get("Content-Length")) > responseLimit) {
        await response.body?.cancel();
        throw new SpendError("The Lightning Address reply is too large or empty.");
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder("utf-8", {fatal:true});
    let size = 0;
    let body = "";
    try {
        while (true) {
            const {done,value} = await reader.read();
            if (done) break;
            size += value.byteLength;
            if (size > responseLimit) throw new SpendError("The Lightning Address reply is too large.");
            body += decoder.decode(value,{stream:true});
        }
        const parsed = JSON.parse(body + decoder.decode());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error();
        if (parsed.status === "ERROR") throw new SpendError(`The Lightning Address ${stage} rejected the request. Check the address and amount.`);
        return parsed;
    } catch (error) {
        await reader.cancel().catch(() => {});
        if (error instanceof SpendError) throw error;
        throw new SpendError(`The Lightning Address ${stage} returned invalid or incomplete JSON.`);
    } finally {
        reader.releaseLock();
    }
}

export function canonicalLightningAddress(input) {
    const address = input.trim();
    const match = /^([a-z0-9][a-z0-9._-]{0,63})@([^@\s]+)$/.exec(address);
    if (address.length > 254 || !match || !publicHost(match[2].toLowerCase())) {
        throw new SpendError("Enter a supported Lightning Address such as name@example.com.");
    }
    const hostname = match[2].toLowerCase();
    return {address: `${match[1]}@${hostname}`, alias: match[1], origin: `https://${hostname}`};
}

export async function resolveLightningAddress(input, sats, allowedOrigins) {
    const {address, alias, origin} = canonicalLightningAddress(input);
    const amount = sats * 1000;
    if (!Number.isSafeInteger(amount) || amount < 1000 || !Number.isInteger(sats)) {
        throw new SpendError("Enter a positive whole-sat amount.");
    }
    if (!allowedOrigins.includes(origin)) throw new SpendError("This Lightning Address domain is unavailable in this wallet. Ask for a BOLT11 invoice.");
    const discovery = await readAddressJson(new URL(`${origin}/.well-known/lnurlp/${encodeURIComponent(alias)}`), "lookup");
    const {minSendable,maxSendable,metadata} = discovery;
    if (discovery.tag !== "payRequest" || !Number.isSafeInteger(minSendable) || minSendable < 1 ||
        !Number.isSafeInteger(maxSendable) || maxSendable < minSendable ||
        typeof metadata !== "string" || typeof discovery.callback !== "string") {
        throw new SpendError("This address does not provide supported LNURL-pay terms. Ask for a BOLT11 invoice.");
    }
    if (amount < minSendable || amount > maxSendable) {
        throw new SpendError("The amount is outside the Lightning Address payment range.");
    }
    let callback;
    let description;
    try {
        callback = httpsEndpoint(discovery.callback);
        if (!allowedOrigins.includes(callback.origin)) {
            throw new SpendError("This address uses a callback outside the supported domains. Ask for a BOLT11 invoice.");
        }
        const items = JSON.parse(metadata);
        if (!Array.isArray(items) || items.some(item => !Array.isArray(item) || typeof item[0] !== "string")) throw new Error();
        const labels = items.filter(item => item[0] === "text/plain");
        if (labels.length !== 1 || typeof labels[0][1] !== "string" || !labels[0][1].trim()) throw new Error();
        description = labels[0][1].slice(0, 512);
    } catch (error) {
        if (error instanceof SpendError) throw error;
        throw new SpendError("The address provided invalid payment metadata or callback.");
    }
    callback.searchParams.set("amount", String(amount));
    const result = await readAddressJson(callback, "invoice callback");
    if (typeof result.pr !== "string" || result.pr.length > 4096) {
        throw new SpendError("The address did not return a supported BOLT11 invoice.");
    }
    const invoice = parseInvoice(result.pr);
    const digest = hex.encode(new Uint8Array(await crypto.subtle.digest("SHA-256",new TextEncoder().encode(metadata))));
    if (invoice.amount !== sats || invoice.descriptionHash !== digest) {
        throw new SpendError("The invoice amount or metadata does not match this Lightning Address request.");
    }
    return {invoice:invoice.request, address, description};
}
