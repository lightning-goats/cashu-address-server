const maximum = 4 * 1024 * 1024;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", {fatal: true});
const random = size => crypto.getRandomValues(new Uint8Array(size));
export function encode(bits) {
    const bytes = bits instanceof Uint8Array ? bits : new Uint8Array(bits);
    let text = "";
    for (let offset = 0; offset < bytes.length; offset += 8192) {
        text += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
    }
    return btoa(text);
}
export const decode = text => Uint8Array.from(atob(text), character => character.charCodeAt(0));
const requestError = () => new Error("The wallet storage operation failed.");

function database() {
    return new Promise((resolve, reject) => {
        const request = indexedDB.open("cas-manual-wallet", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("vault");
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(requestError());
        request.onblocked = () => reject(requestError());
    });
}

function accountKey(context) {
    return JSON.stringify([context.owner, context.mint]);
}

function lookup(store, context, found) {
    const key = accountKey(context);
    store.get(key).onsuccess = ({target}) => {
        if (target.result) {
            found(target.result, key);
            return;
        }
        store.get("active").onsuccess = ({target: legacyRequest}) => {
            const legacy = legacyRequest.result;
            if (legacy?.owner === context.owner && legacy.mint === context.mint) {
                found(legacy, "active");
            } else {
                found(undefined, !context.multipleAccounts && !legacy ? "active" : key);
            }
        };
    };
}

async function readEnvelope(context) {
    const db = await database();
    try {
        return await new Promise((resolve, reject) => {
            const transaction = db.transaction("vault");
            transaction.onabort = () => reject(requestError());
            lookup(transaction.objectStore("vault"), context, resolve);
        });
    } finally {
        db.close();
    }
}

// One strict-durability transaction changes the entire encrypted snapshot.
async function replaceEnvelope(context, previous, next) {
    const db = await database();
    try {
        await new Promise((resolve, reject) => {
            const tx = db.transaction("vault", "readwrite", {durability: "strict"});
            const store = tx.objectStore("vault");
            let conflict = false;
            lookup(store, context, (current, key) => {
                if (current?.id !== previous?.id || current?.revision !== previous?.revision) {
                    conflict = true;
                    tx.abort();
                    return;
                }
                store.put(next, key);
            });
            tx.oncomplete = resolve;
            tx.onabort = () => reject(conflict ? new Error("The wallet changed in another tab.") : requestError());
        });
    } finally {
        db.close();
    }
}

export function withWalletWriter(action) {
    if (!navigator.locks) throw new Error("This browser does not support the wallet's writer lock.");
    return navigator.locks.request("cas-manual-wallet-writer", action);
}

function validateEnvelope(box, context) {
    const fields = ["version", "owner", "mint", "id", "revision", "salt", "iv", "ciphertext"];
    if (!box || Object.keys(box).length !== fields.length || !fields.every(key => Object.hasOwn(box, key)) ||
        box.version !== 1 || box.owner !== context.owner || box.mint !== context.mint ||
        typeof box.id !== "string" || !/^[a-f0-9]{32}$/.test(box.id) ||
        !Number.isSafeInteger(box.revision) || box.revision < 0 ||
        typeof box.salt !== "string" || decode(box.salt).length !== 16 ||
        typeof box.iv !== "string" || decode(box.iv).length !== 12 ||
        typeof box.ciphertext !== "string" || box.ciphertext.length > maximum ||
        decode(box.ciphertext).length < 17) {
        throw new Error("This is not a compatible wallet backup.");
    }
}

const binding = box => encoder.encode(JSON.stringify([
    "cas-manual-wallet", box.version, box.id, box.owner, box.mint, box.salt, box.revision,
]));

async function derive(passphrase, salt) {
    const material = await crypto.subtle.importKey("raw", encoder.encode(passphrase), "PBKDF2", false, ["deriveKey"]);
    return crypto.subtle.deriveKey({
        name: "PBKDF2", hash: "SHA-256", salt: decode(salt), iterations: 600000,
    }, material, {name: "AES-GCM", length: 256}, false, ["encrypt", "decrypt"]);
}

async function seal(template, state, key) {
    const iv = random(12);
    const ciphertext = await crypto.subtle.encrypt({
        name: "AES-GCM", iv, additionalData: binding(template),
    }, key, encoder.encode(JSON.stringify(state)));
    const box = {...template, iv: encode(iv), ciphertext: encode(ciphertext)};
    if (box.ciphertext.length > maximum) throw new Error("The wallet exceeds the storage limit.");
    return box;
}

async function unseal(box, key) {
    try {
        const value = await crypto.subtle.decrypt({
            name: "AES-GCM", iv: decode(box.iv), additionalData: binding(box),
        }, key, decode(box.ciphertext));
        return JSON.parse(decoder.decode(value));
    } catch {
        throw new Error("The wallet could not be unlocked with that passphrase.");
    }
}

export async function walletExists(context) {
    return Boolean(await readEnvelope(context));
}

class Session {
    #key;
    #id;
    #context;
    constructor(key, id, context) {
        this.#key = key;
        this.#id = id;
        this.#context = context;
    }

    async read() {
        const box = await readEnvelope(this.#context);
        validateEnvelope(box, this.#context);
        if (box.id !== this.#id) throw new Error("Unlock the current wallet again.");
        return {box, state: await unseal(box, this.#key)};
    }

    async commit(box, state) {
        if (box.id !== this.#id || box.revision === Number.MAX_SAFE_INTEGER) {
            throw new Error("The wallet revision is invalid.");
        }
        const next = await seal({...box, revision: box.revision + 1}, state, this.#key);
        await replaceEnvelope(this.#context, box, next);
        return next;
    }
}

export function createVault(context, passphrase, state) {
    return withWalletWriter(async () => {
        if (await readEnvelope(context)) throw new Error("A wallet already exists.");
        const id = Array.from(random(16), byte => byte.toString(16).padStart(2, "0")).join("");
        const template = {version: 1, owner: context.owner, mint: context.mint, id, revision: 0, salt: encode(random(16))};
        const key = await derive(passphrase, template.salt);
        await replaceEnvelope(context, undefined, await seal(template, state, key));
        return new Session(key, id, context);
    });
}

export async function unlockVault(context, passphrase) {
    const box = await readEnvelope(context);
    validateEnvelope(box, context);
    const key = await derive(passphrase, box.salt);
    await unseal(box, key);
    return new Session(key, box.id, context);
}

export function requireReconciled(state) {
    if (state.restoreCheck) throw new Error("Check the restored wallet's proof states before starting a new operation.");
}

export function restoreVault(context, passphrase, backup) {
    return withWalletWriter(async () => {
        if (await readEnvelope(context)) throw new Error("Restore requires an empty wallet for this account.");
        if (backup.size > maximum + 2048) throw new Error("The backup is too large.");
        let box;
        try {
            box = JSON.parse(await backup.text());
            validateEnvelope(box, context);
        } catch {
            throw new Error("This is not a compatible wallet backup.");
        }
        const key = await derive(passphrase, box.salt);
        const state = await unseal(box, key);
        if (box.revision === Number.MAX_SAFE_INTEGER) throw new Error("The wallet revision is invalid.");
        // Old backups must never recreate access or an unused grant. Preserve
        // pending plans, prior decisions, outbox and history for reconciliation.
        delete state.agentAccess;
        const restored = await seal({...box, revision: box.revision + 1}, {...state, restoreCheck: true}, key);
        await replaceEnvelope(context, undefined, restored);
        return new Session(key, box.id, context);
    });
}
