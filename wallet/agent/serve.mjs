// One TENANT per process. Keep the loopback socket behind a dedicated TLS
// gateway. The private file goes only to the wallet operator.
import {readFile, writeFile} from "node:fs/promises";
import {privateServer} from "./mcp.mjs";
import {privateBridge} from "./bridge.mjs";

async function main() {
    process.umask(0o077);
    const [, , path, output] = process.argv;
    if (!path || !output) throw new Error();
    const settings = JSON.parse(await readFile(path,"utf8"));
    if (!Number.isSafeInteger(settings.port) || settings.port < 1024 || settings.port > 65535) throw new Error();
    const bridge = privateBridge(settings);
    const server = privateServer(settings,bridge.call);
    bridge.attach(server);
    await new Promise((resolve,reject) => {
        server.once("error",reject);
        server.listen(settings.port,"127.0.0.1",resolve);
    });
    try {
        await writeFile(output,JSON.stringify(bridge.createPairing()),{flag:"wx",mode:0o600});
    } catch (error) {
        server.close();
        throw error;
    }
    console.log("Private wallet listener ready on loopback. Pairing expires in five minutes.");
}

main().catch(() => {
    console.error("Private wallet connection unavailable. Check settings and use a fresh private output path.");
    process.exitCode = 1;
});
