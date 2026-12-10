import {bech32} from "@scure/base";
import {canonicalLightningAddress} from "./lightning-address.js";
import {SpendError} from "./spend.js";

const addressPath = "/.well-known/lnurlp/";

export function lightningAddressQr(address) {
    const {alias, origin} = canonicalLightningAddress(address);
    const url = new URL(addressPath + encodeURIComponent(alias), origin);
    return bech32.encode("lnurl", bech32.toWords(new TextEncoder().encode(url.href)), 4096).toUpperCase();
}

export function paymentInput(raw) {
    const text = raw.trim();
    const cashu = text.replace(/^cashu:/i, "");
    if (cashu.length <= 131072 && /^cashu[AB][\w+/=-]+$/.test(cashu)) return {type:"token", value:cashu};
    if (cashu.length <= 8192 && /^(?:creqA|CREQB|creqb)[a-z0-9_=-]+$/i.test(cashu)) {
        return {type:"request", value:cashu};
    }
    const lightning = text.replace(/^lightning:/i, "");
    if (lightning.length <= 4096 && /^lnbc[0-9][a-z0-9]+$/i.test(lightning)) {
        return {type:"invoice", value:lightning};
    }
    if (lightning.length <= 4096 && /^lnurl1/i.test(lightning)) {
        try {
            const {prefix, words} = bech32.decode(lightning, 4096);
            const url = new URL(new TextDecoder("utf-8", {fatal:true}).decode(bech32.fromWords(words)));
            if (prefix === "lnurl" && url.protocol === "https:" && !url.username && !url.password &&
                !url.port && !url.search && !url.hash && url.pathname.startsWith(addressPath)) {
                const alias = decodeURIComponent(url.pathname.slice(addressPath.length));
                if (/^[a-z0-9][a-z0-9._-]{0,63}$/.test(alias)) {
                    return {type:"address", value:canonicalLightningAddress(`${alias}@${url.hostname}`).address};
                }
            }
        } catch { /* The scanner may continue looking for a payment it can open. */ }
        throw new SpendError("This LNURL is unsupported. Ask for a Lightning address or BOLT11 invoice.");
    }
    if (lightning.length <= 254 && /^[a-z0-9][a-z0-9._-]{0,63}@[a-z0-9.-]+$/i.test(lightning)) {
        return {type:"address", value:canonicalLightningAddress(lightning).address};
    }
    throw new SpendError("Scan or paste a Lightning invoice, Lightning address, Cashu request, or Cashu token.");
}
