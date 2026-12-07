#!/usr/bin/env node
// Offline opener. The recovery code arrives on stdin and the token goes to a new protected file.
import { createDecipheriv } from "node:crypto";
import { constants } from "node:fs";
import { open, unlink } from "node:fs/promises";

const [input, output, ...rest] = process.argv.slice(2);
if (!input || !output || rest.length || process.stdin.isTTY) {
    process.stderr.write("Usage: pipe the recovery code to open-export.mjs <encrypted-file> <new-token-file>\n");
    process.exit(2);
}

const magic = Buffer.from("CASREC1\n");
const header = 20;
const tag = 16;
const limit = header + tag + 256 * 1024;

async function codeFromStdin() {
    let input = Buffer.alloc(0);
    for await (const chunk of process.stdin) {
        if (input.length + chunk.length > 128) throw new Error("Invalid recovery code.");
        const previous = input;
        input = Buffer.concat([input, chunk]);
        previous.fill(0);
        chunk.fill(0);
    }
    const code = input.toString("utf8").trim();
    input.fill(0);
    if (!/^casrk1_[A-Za-z0-9_-]{43}$/.test(code)) throw new Error("Invalid recovery code.");
    const key = Buffer.from(code.slice(7), "base64url");
    if ("casrk1_" + key.toString("base64url") !== code) {
        key.fill(0);
        throw new Error("Invalid recovery code.");
    }
    return key;
}

async function readContainer() {
    const source = await open(input, constants.O_RDONLY | constants.O_NONBLOCK);
    try {
        const info = await source.stat();
        if (!info.isFile() || info.size < header + tag + 7 || info.size > limit) {
            throw new Error("Unsupported Cashu recovery file.");
        }
        const data = Buffer.alloc(info.size + 1);
        let length = 0;
        while (length < data.length) {
            const {bytesRead} = await source.read(data, length, data.length - length, length);
            if (!bytesRead) break;
            length += bytesRead;
        }
        if (length !== info.size || !data.subarray(0, magic.length).equals(magic)) throw new Error("Unsupported Cashu recovery file.");
        return data.subarray(0, length);
    } finally {
        await source.close();
    }
}

async function writeToken(data) {
    const target = await open(output, "wx", 0o600);
    try {
        await target.writeFile(data);
        await target.sync();
    } catch (error) {
        await unlink(output).catch(() => {});
        throw error;
    } finally {
        await target.close();
    }
}

let key;
let plaintext;
try {
    const data = await readContainer();
    key = await codeFromStdin();
    try {
        const decipher = createDecipheriv("aes-256-gcm", key, data.subarray(magic.length, header), {authTagLength: tag});
        decipher.setAAD(data.subarray(0, header));
        decipher.setAuthTag(data.subarray(-tag));
        const unauthenticated = decipher.update(data.subarray(header, -tag));
        try {
            plaintext = Buffer.concat([unauthenticated, decipher.final()]);
        } finally {
            unauthenticated.fill(0);
        }
        if (!/^cashuA[A-Za-z0-9_-]+={0,2}$/.test(new TextDecoder("utf-8", {fatal: true}).decode(plaintext))) throw new Error();
    } catch (_) {
        throw new Error("The recovery code does not match this file, or the file was changed.");
    }
    await writeToken(plaintext);
    process.stderr.write("Created a private Cashu token file. Import it with the original wallet spending key.\n");
} catch (error) {
    process.stderr.write(error.code === "EEXIST" ? "Choose a new output filename.\n" :
        error.code ? "Could not read the recovery file or write the private token file.\n" : `${error.message}\n`);
    process.exitCode = 1;
} finally {
    key?.fill(0);
    plaintext?.fill(0);
}
