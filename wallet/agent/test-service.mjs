// Exercise the actual private listener with a disposable registration and
// a synthetic OAuth token. The process remains on loopback without an edge.
import {strict as assert} from "node:assert";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {mkdtemp,readFile,rm,stat,writeFile} from "node:fs/promises";
import {createServer} from "node:net";
import {tmpdir} from "node:os";
import {fileURLToPath} from "node:url";
import {setTimeout as pause} from "node:timers/promises";
import {SignJWT,generateKeyPair,exportJWK} from "jose";
import {WebSocket} from "ws";

const temp = await mkdtemp(tmpdir()+"/cas-access-");
const file = temp+"/reader.json";
const pairing = temp+"/owner.json";
const host = "127.0.0.1";
const reserve = createServer().listen(0,host);
await once(reserve,"listening");
const port = reserve.address().port;
await new Promise(done=>reserve.close(done));
const endpoint = host+":"+port;
const executable = process.env.CAS_MCP_BUNDLE ? process.env.CAS_MCP_BUNDLE+"/wallet/agent/serve.mjs"
    : fileURLToPath(new URL("./serve.mjs",import.meta.url));
const child = () => spawn(process.execPath,[executable,file,pairing],{
    stdio:"ignore",env:{PATH:process.env.PATH},
});
let server,socket;
let stage = "configuration";
try {
    const {privateKey,publicKey} = await generateKeyPair("ES256");
    const settings = {issuer:"https://issuer.invalid/",resource:"https://"+endpoint+"/mcp",
        port, walletBinding:"a".repeat(64),subject:crypto.randomUUID(),clientId:"test",walletOrigin:"https://wallet.invalid",
        jwks:{keys:[{...await exportJWK(publicKey),alg:"ES256",kid:"example",use:"sig"}]}};
    await writeFile(file,JSON.stringify(settings),{mode:0o600});
    stage = "start";
    server = child();
    const done = once(server,"exit");
    for (let i=0;i<200;i++) {
        if (await stat(pairing).catch(()=>null)) break;
        if (server.exitCode !== null) throw new Error();
        await pause(25);
    }
    assert.equal((await stat(pairing)).mode & 0o777,0o600);
    const privateFile = await readFile(pairing,"utf8");
    const link = JSON.parse(privateFile);
    assert.equal(link.bridge,"wss://"+endpoint+"/wallet-link");
    assert(link.expires>Date.now() && link.expires <= Date.now()+300000);
    stage = "read-only discovery";
    const request = path => "http://"+endpoint+path;
    const metadata = await fetch(request("/.well-known/oauth-protected-resource/mcp"));
    assert.deepEqual((await metadata.json()).scopes_supported,["wallet:read"]);
    const bearer = await new SignJWT({iss:settings.issuer,aud:settings.resource,sub:settings.subject,
        client_id:settings.clientId,scope:"wallet:read wallet:prepare wallet:execute"})
        .setIssuedAt().setExpirationTime("60s").setProtectedHeader({alg:"ES256",typ:"at+jwt",kid:"example"}).sign(privateKey);
    async function invoke(method,params) {
        const res = await fetch(request("/mcp"),{method:"POST",redirect:"error",headers:{
            Authorization:"Bearer "+bearer,"Content-Type":"application/json",Accept:"application/json, text/event-stream",
        },body:JSON.stringify({jsonrpc:"2.0",id:1,method,params})});
        assert.equal(res.status,200);
        return (await res.json()).result;
    }
    assert.equal((await invoke("tools/list",{})).tools.length,5);
    assert((await invoke("tools/call",{name:"wallet_info",arguments:{}})).isError);
    assert((await invoke("tools/call",{name:"execute_payment",arguments:{operation_id:crypto.randomUUID()}})).isError);
    stage = "fresh owner pairing";
    socket = new WebSocket("ws://"+endpoint+"/wallet-link",{origin:settings.walletOrigin});
    await once(socket,"open");
    let reply = once(socket,"message");
    socket.send(JSON.stringify({type:"link",principal:link.principal,walletBinding:link.walletBinding,secret:link.secret}));
    const confirmation = JSON.parse((await reply)[0]);
    assert.equal(confirmation.type,"verified");
    assert.equal(confirmation.allowReturn,false);
    reply = once(socket,"message");
    socket.send(JSON.stringify({type:"accept"}));
    assert.equal(JSON.parse((await reply)[0]).type,"ready");
    socket.close();
    await once(socket,"close");
    server.kill();
    await done;
    stage = "no overwrites";
    server = child();
    assert.equal((await once(server,"exit"))[0],1);
    assert.equal(await readFile(pairing,"utf8"),privateFile);
    console.log("PASS real loopback entry point, owner-only file, five read tools by default despite broader token, no overwrite");
} catch {
    console.error("FAIL private service",stage);
    process.exitCode=1;
} finally {
    socket?.terminate();
    if (server?.exitCode===null && !server.killed) server.kill();
    await rm(temp,{recursive:true,force:true});
}
