const MAGIC = new TextEncoder().encode("CASREC1\n");
const NONCE_BYTES = 12;
const HEADER_BYTES = MAGIC.length + NONCE_BYTES;
const TAG_BYTES = 16;
const MAX_TOKEN_BYTES = 256 * 1024;
export const MAX_RECOVERY_FILE_BYTES = HEADER_BYTES + MAX_TOKEN_BYTES + TAG_BYTES;

const KEY_PREFIX = "casrk1_";
const TOKEN = /^cashuA[A-Za-z0-9_-]+={0,2}$/;

function keyText(bytes) {
    return KEY_PREFIX + btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

function keyBytes(code) {
    code = code.trim();
    if (!/^casrk1_[A-Za-z0-9_-]{43}$/.test(code)) throw new Error("Enter the recovery code saved with this file.");
    const encoded = code.slice(KEY_PREFIX.length).replaceAll("-", "+").replaceAll("_", "/");
    const bytes = Uint8Array.from(atob(encoded + "="), (value) => value.charCodeAt(0));
    if (keyText(bytes) !== code) {
        bytes.fill(0);
        throw new Error("Enter the recovery code saved with this file.");
    }
    return bytes;
}

export async function encryptToken(token) {
    if (!TOKEN.test(token) || token.length > MAX_TOKEN_BYTES) throw new Error("Export a valid Cashu recovery token first.");
    const header = new Uint8Array(HEADER_BYTES);
    header.set(MAGIC);
    const iv = crypto.getRandomValues(header.subarray(MAGIC.length));
    const bytes = crypto.getRandomValues(new Uint8Array(32));
    const plaintext = new TextEncoder().encode(token);
    try {
        const key = await crypto.subtle.importKey("raw", bytes, "AES-GCM", false, ["encrypt"]);
        const encrypted = await crypto.subtle.encrypt({name: "AES-GCM", iv, additionalData: header, tagLength: 128}, key, plaintext);
        const file = new Uint8Array(header.length + encrypted.byteLength);
        file.set(header);
        file.set(new Uint8Array(encrypted), header.length);
        return {file, code: keyText(bytes)};
    } finally {
        bytes.fill(0);
        plaintext.fill(0);
    }
}

export async function decryptToken(file, code) {
    if (file.length < HEADER_BYTES + TAG_BYTES + 7 || file.length > MAX_RECOVERY_FILE_BYTES
        || MAGIC.some((byte, index) => file[index] !== byte)) {
        throw new Error("Choose a supported Cashu recovery file.");
    }
    const bytes = keyBytes(code);
    try {
        const key = await crypto.subtle.importKey("raw", bytes, "AES-GCM", false, ["decrypt"]);
        let plaintext;
        try {
            plaintext = new Uint8Array(await crypto.subtle.decrypt({name: "AES-GCM",
                iv: file.subarray(MAGIC.length, HEADER_BYTES), additionalData: file.subarray(0, HEADER_BYTES), tagLength: 128},
            key, file.subarray(HEADER_BYTES)));
            const token = new TextDecoder("utf-8", {fatal: true}).decode(plaintext);
            if (!TOKEN.test(token)) throw new Error();
            return token;
        } catch (_) {
            throw new Error("The recovery code does not match this file, or the file was changed.");
        } finally {
            plaintext?.fill(0);
        }
    } finally {
        bytes.fill(0);
    }
}
