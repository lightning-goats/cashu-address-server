// An isolated nak relay, reached over a TLS socket. The edge copies
// bytes without parsing, replaying or acknowledging Nostr messages.
import {strict as assert} from "node:assert";
import {execFileSync,spawn} from "node:child_process";
import {createHash} from "node:crypto";
import {once} from "node:events";
import {readFileSync,lstatSync,mkdtempSync} from "node:fs";
import * as net from "node:net";
import {networkInterfaces} from "node:os";
import {isAbsolute} from "node:path";
import {setTimeout as pause} from "node:timers/promises";
import {createServer} from "node:tls";

const loopback="127.0.0.1";

export async function relayEdge(hostname="relay.example.com") {
    assert(["relay.example.com","relay.invalid"].includes(hostname));
    assert(process.getuid()!==0 && process.env.CAS_TEST_GUEST_RECOVERY==="1");
    assert.deepEqual(Object.keys(networkInterfaces()),["lo"]);
    const binary=process.env.CAS_TEST_NAK;
    assert(isAbsolute(binary) && lstatSync(binary).isFile());
    assert.equal(createHash("sha256").update(readFileSync(binary)).digest("hex"),process.env.CAS_TEST_NAK_SHA256);
    const env={HOME:mkdtempSync(process.cwd()+"/disposable-relay-"),PATH:process.env.PATH};
    const version=execFileSync(binary,["--version"],{env,stdio:["ignore","pipe","pipe"],timeout:3000});
    assert.equal(version.toString().trim(),"nak version v0.20.7");

    // The launcher only runs in a fresh per-test network namespace.
    const vacant=net.createServer(socket=>socket.destroy());
    vacant.listen(0,loopback);
    await once(vacant,"listening");
    const port=vacant.address().port;
    vacant.close();
    await once(vacant,"close");
    const sockets=new Set();
    let opened=0,failed=false;
    const tls=createServer({
        key:readFileSync("server.key"),cert:readFileSync("server.crt"),minVersion:"TLSv1.3",
    },front=>{
        if (front.servername!==hostname || front.getProtocol()!=="TLSv1.3") {
            failed=true;
            front.destroy();
            return;
        }
        opened++;
        const back=net.connect(port,loopback);
        for (const stream of [front,back]) {
            sockets.add(stream);
            stream.on("error",()=>stream.destroy());
            stream.on("close",()=>{
                sockets.delete(stream);
                front.destroy();
                back.destroy();
            });
        }
        front.pipe(back).pipe(front);
    });
    // Validate the ephemeral TLS material before starting a child that
    // would otherwise keep the process alive on a setup failure.
    const child=spawn(binary,["serve","--hostname",loopback,"--port",String(port)],{env,stdio:"ignore"});
    function stopChild() {
        if (child.exitCode===null && !child.signalCode) child.kill();
    }
    process.once("exit",stopChild);
    const exit=once(child,"close");
    async function close() {
        if (tls.listening) tls.close();
        for (const socket of sockets) socket.destroy();
        stopChild();
        await exit;
        process.off("exit",stopChild);
    }
    try {
        const limit=Date.now()+5000;
        while (true) {
            assert(child.exitCode===null && !child.signalCode && Date.now()<limit);
            const check=net.connect(port,loopback);
            const ready=await once(check,"connect").then(()=>true,()=>false);
            check.destroy();
            if (ready) break;
            await pause(50);
        }
        tls.listen(0,loopback);
        await once(tls,"listening");
        return {
            authority:loopback+":"+tls.address().port,
            verify() {
                assert(!failed && opened>0 && child.exitCode===null && !child.signalCode);
                console.log("PASS independent nak v0.20.7 relay, TLS 1.3 connections",opened);
            },
            close,
        };
    } catch(error) {
        await close();
        throw error;
    }
}
