import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtemp, readFile, rm, stat, writeFile} from "node:fs/promises";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {fileURLToPath} from "node:url";
import {decryptToken, encryptToken, MAX_RECOVERY_FILE_BYTES} from "../../web/recovery-file.mjs";

const token = "cashuA" + Buffer.from(JSON.stringify({token: [{mint: "https://mint.example.com", proofs: [
    {id: "fixture-id", amount: 1, secret: "fixture-proof", C: "fixture-signature"},
]}], unit: "sat"})).toString("base64url");
const first = await encryptToken(token);
const second = await encryptToken(token);
assert.notEqual(first.code, second.code);
assert.notDeepEqual(first.file, second.file);
assert.equal(await decryptToken(first.file, first.code), token);
assert.equal(Buffer.from(first.file).includes(token), false);
await assert.rejects(decryptToken(first.file, second.code), /does not match/);
const tampered = first.file.slice();
tampered[tampered.length - 1] ^= 1;
await assert.rejects(decryptToken(tampered, first.code), /does not match/);
await assert.rejects(decryptToken(first.file.subarray(0, 20), first.code), /supported/);
await assert.rejects(decryptToken(new Uint8Array(MAX_RECOVERY_FILE_BYTES + 1), first.code), /supported/);

const directory = await mkdtemp(join(tmpdir(), "cas-recovery-file-"));
try {
    const backup = join(directory, "backup.casecash");
    const damaged = join(directory, "damaged.casecash");
    const recovered = join(directory, "restored.token");
    await writeFile(backup, first.file);
    await writeFile(damaged, tampered);
    const script = fileURLToPath(new URL("open-export.mjs", import.meta.url));
    const run = (file, code) => {
        const result = spawnSync(process.execPath, [script, file, recovered], {input: code + "\n", encoding: "utf8"});
        assert.ifError(result.error);
        return result;
    };
    const bad = run(backup, second.code);
    assert.equal(bad.status, 1);
    assert.equal(bad.stdout, "");
    assert.equal(bad.stderr.includes(second.code), false);
    assert.equal(run(damaged, first.code).status, 1);
    await assert.rejects(stat(recovered), {code: "ENOENT"});
    const good = run(backup, first.code);
    assert.equal(good.status, 0, good.stderr);
    assert.equal(good.stdout, "");
    assert.equal(good.stderr.includes(token), false);
    assert.equal((await stat(recovered)).mode & 0o777, 0o600);
    assert.equal(await readFile(recovered, "utf8"), token);
    assert.equal(run(backup, first.code).status, 1);
    assert.equal(await readFile(recovered, "utf8"), token);
} finally {
    await rm(directory, {recursive: true});
}
console.log("Web Crypto and the offline opener agree. Wrong keys, tampering, and overwrites were refused.");
