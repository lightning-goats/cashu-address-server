// Offline TLS 1.3 and HTTP upgrade over connected in-memory streams.
// No listen(), TCP, DNS, host trust modifications or persisted key material.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {createRequire} from "node:module";
import {createServer} from "node:https";
import {Duplex,PassThrough} from "node:stream";
import * as tls from "node:tls";
import {failure} from "../fixture.mjs";
import {Local,secureTransport,uri} from "./relay.mjs";

const {WebSocketServer} = createRequire(import.meta.url)("ws");
const hostname = new URL(uri).hostname;
const stats = {checked:0,upgraded:0,connected:0};
let stage = "ephemeral test certificate";

function identity() {
    // OpenSSL reads only inline test configuration. Never log stdout or stderr.
    const child = spawnSync("openssl",["req","-new","-x509","-newkey","ec",
        "-pkeyopt","ec_paramgen_curve:P-256","-noenc","-days","1","-config","/dev/null",
        "-subj","/CN="+hostname,"-addext","subjectAltName=DNS:"+hostname,
        "-addext","keyUsage=critical,digitalSignature","-addext","extendedKeyUsage=serverAuth",
        "-keyout","-","-out","-"],{
        timeout:5000, stdio:["ignore","pipe","pipe"],
        env:{PATH:process.env.PATH,OPENSSL_CONF:"/dev/null"},
    });
    assert.equal(child.status,0);
    const split = child.stdout.indexOf("-----BEGIN CERTIFICATE-----");
    assert(split > 0);
    return {key:child.stdout.subarray(0,split),cert:child.stdout.subarray(split)};
}
function serverTransport(register) {
    const {key,cert} = identity();
    const server = createServer({key,cert,minVersion:"TLSv1.3"});
    key.fill(0);
    const wss = new WebSocketServer({noServer:true,perMessageDeflate:false,maxPayload:256*1024});
    server.on("upgrade",(req,socket,head)=>{
        assert.equal(req.headers.host,hostname);
        assert.equal(req.url,"/");
        assert.equal(socket.getProtocol(),"TLSv1.3");
        stats.upgraded++;
        wss.handleUpgrade(req,socket,head,connection=>{
            register(connection);
            stats.connected++;
        });
    });
    return servername => {
        const a = new PassThrough(), b = new PassThrough();
        const recipient = Duplex.from({readable:a,writable:b});
        const caller = Duplex.from({readable:b,writable:a});
        server.emit("connection",recipient);
        const encrypted = tls.connect({
            socket:caller,ca:cert,servername,minVersion:"TLSv1.3",rejectUnauthorized:true,
        });
        encrypted.once("secureConnect",()=>{
            assert(encrypted.authorized);
            assert.equal(encrypted.getProtocol(),"TLSv1.3");
            stats.checked++;
        });
        return encrypted;
    };
}

async function run() {
    let connect;
    secureTransport(register=>{
        connect = serverTransport(register);
        return () => connect(hostname);
    });
    stage = "transport isolation";
    const wrong = connect("wrong.invalid"), refused = [];
    wrong.on("error",e => refused.push(e.code));
    await new Promise(resolve=>wrong.once("close",resolve));
    // Duplex.from may also signal the peer's teardown on failed TLS.
    assert.equal(refused[0],"ERR_TLS_CERT_ALTNAME_INVALID");
    if (refused.length > 1) assert.deepEqual(refused.slice(1),["ABORT_ERR"]);
    assert.deepEqual(stats,{checked:0,upgraded:0,connected:0});
    assert.throws(()=>new Local("wss://other.invalid"));
    assert.throws(()=>new Local("ws://relay.invalid"));
    const cases = new Map([
        ["interop","./interop.mjs"],["one-mint","./one-mint.mjs"],
        ["lifecycle","./lifecycle.mjs"],["zap","./zap.mjs"],["shared","./shared.mjs"],
    ]);
    stage = "validated upgrade";
    const test = cases.get(process.argv[3]);
    assert(test);
    await import(test);
    if (process.exitCode) return;
    assert(stats.checked >= 2);
    assert.equal(stats.checked,stats.upgraded);
    assert.equal(stats.upgraded,stats.connected);
    console.log("PASS wrong TLS identity refused, authenticated WebSocket upgrades",stats.checked);
}
await run().catch(error=>failure(stage,error));
