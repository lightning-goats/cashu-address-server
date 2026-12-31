import {Amount} from "@cashu/cashu-ts";

// Vaults, recovery plans and the mint wire format use whole numeric sats.
// Keep SDK classes out of structuredClone and encrypted JSON snapshots.
export function sats(value) {
    const n = value instanceof Amount ? value.toNumber() : value;
    if (!Number.isSafeInteger(n) || n < 0) throw new Error("Invalid wallet amount.");
    return n;
}

export function sum(proofs) {
    return proofs.reduce((total, {amount}) => sats(total + sats(amount)), 0);
}

export function stored(item) {
    return {...item, amount: sats(item.amount)};
}

export function forSdk(item) {
    return {...item, amount: Amount.from(sats(item.amount))};
}

export function storedQuote(quote) {
    return {...stored(quote), fee_reserve: sats(quote.fee_reserve)};
}

export function sdkQuote(quote) {
    return {...forSdk(quote), fee_reserve: Amount.from(sats(quote.fee_reserve))};
}

// Amount.toJSON emits a decimal string. Inspect the original object before
// serializing so numeric protocol fields stay numeric across SDK upgrades.
export function mintBody(body) {
    return JSON.stringify(body, function (key, value) {
        if (this[key] instanceof Amount) return sats(this[key]);
        if (typeof value === "bigint") return sats(Number(value));
        if (key === "amount" || key === "fee_reserve") return sats(value);
        return value;
    });
}
