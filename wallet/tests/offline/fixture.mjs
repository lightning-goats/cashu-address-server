import {spawn} from "node:child_process";
import {once} from "node:events";
import {fileURLToPath} from "node:url";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";

export function fixture(python, mode = 'direct') {
    assert(['direct','principal','invoice','old','simulation'].includes(mode));
    const file = ['direct','principal'].includes(mode) ? './mint.py' :
        mode === 'simulation' ? './one_mint.py' : './invoices.py';
    if (!python || !process.env.PYTHONPATH) throw new Error("test interpreter and sources required");
    const args = ["old","principal"].includes(mode) ? ["--"+mode] : [];
    const child = spawn(python, ["-Bu", fileURLToPath(new URL(file, import.meta.url)), ...args], {
        env: {PYTHONPATH: process.env.PYTHONPATH, PATH: process.env.PATH},
        stdio: ["pipe", "pipe", "pipe"],
    });
    const exit = once(child, "close");
    const replies = createInterface({input:child.stdout})[Symbol.asyncIterator]();
    const errors = createInterface({input:child.stderr});
    errors.on("line", line => {
        if (/^fixture [A-Za-z]+ at [0-9,]*$/.test(line)) console.error(line);
    });
    let queue = Promise.resolve();
    return {
        rpc(request) {
            const job = queue.then(async () => {
                assert(child.stdin.writable);
                child.stdin.write(JSON.stringify(request)+"\n");
                const {value, done} = await replies.next();
                assert(!done);
                return JSON.parse(value);
            });
            queue = job.catch(() => {});
            return job;
        },
        async close() {
            child.stdin.end();
            const [status] = await exit;
            assert.equal(status, 0);
        },
    };
}

// Report a fixed stage name and source line, without error payloads or state.
export function failure(stage, error) {
    const lines = [...String(error.stack).matchAll(/\/([a-z-]+\.m?js):(\d+):\d+/g)]
        .map(([,file,line]) => file+":"+line).slice(0, 5).join(" ");
    console.error("FAIL", stage, error.constructor.name, lines);
    process.exitCode = 1;
}
