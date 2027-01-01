// Loopback-only gateway for the unchanged staged serve.mjs. The browser and
// both SDKs reach the same resource through nginx. Nothing is installed.
import {strict as assert} from "node:assert";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {readFileSync,statSync,writeFileSync} from "node:fs";
import {request} from "node:https";
import {createServer} from "node:net";
import {createInterface} from "node:readline";
import {setTimeout as pause} from "node:timers/promises";

const host = "wallet-agent.example.invalid";
const loopback = "127.0.0.1";
const marker = {flag:"wx",mode:0o600};
const running = proc => proc && proc.exitCode===null && proc.signalCode===null;
async function stop(proc) {
    if (!running(proc)) return;
    const done = once(proc,"exit");
    proc.kill("SIGTERM");
    await done;
}

async function ports() {
    const sockets = [createServer(),createServer()];
    try {
        for (const socket of sockets) {
            socket.listen(0,loopback);
            await once(socket,"listening");
        }
        return sockets.map(socket=>socket.address().port);
    } finally {
        for (const socket of sockets) socket.close();
    }
}

// Route to the loopback listener while preserving the original URL,
// validated DNS certificate name, TLS SNI and Host. Never follow redirects.
function route(port) {
    return async (input,init)=>{
        const req = new Request(input,init);
        const url = new URL(req.url);
        assert.equal(url.origin,"https://"+host);
        const body = req.body ? Buffer.from(await req.arrayBuffer()) : undefined;
        const headers = Object.fromEntries(req.headers);
        headers.host = host;
        if (body) headers["content-length"]=String(body.length);
        return new Promise((resolve,reject)=>{
            const upstream = request({hostname:loopback,port,servername:host,method:req.method,
                agent:false,path:url.pathname+url.search,headers,signal:req.signal},res=>{
                const chunks = [];
                res.on("error",reject);
                res.on("data",chunk=>chunks.push(chunk));
                res.on("end",()=>{
                    try {
                        const response = new Response([204,304].includes(res.statusCode) ? null : Buffer.concat(chunks),
                            {status:res.statusCode,headers:res.headers});
                        Object.defineProperty(response,"url",{value:url.href});
                        resolve(response);
                    } catch (error) { reject(error); }
                });
            });
            upstream.on("error",reject);
            upstream.end(body);
        });
    };
}

export async function stagedGateway(root,bundle) {
    assert(/^\/tmp\/cas-browser\.[a-zA-Z0-9]{8}$/.test(root));
    const [tls,port] = await ports();
    const config = root+"/gateway.conf";
    writeFileSync(config,`
worker_processes 1;
pid ${root}/gateway.pid;
error_log /dev/null crit;
events { worker_connections 128; }
http {
    access_log off;
    client_body_temp_path ${root}/body;
    proxy_temp_path ${root}/proxy;
    server {
        listen 127.0.0.1:${tls} ssl;
        server_name wallet-agent.example.invalid;
        ssl_certificate ${root}/server.crt;
        ssl_certificate_key ${root}/server.key;
        if ($http_host != wallet-agent.example.invalid) { return 421; }
        client_max_body_size 16k;
        client_body_buffer_size 16k;
        proxy_http_version 1.1;
        proxy_buffering off;
        proxy_next_upstream off;
        proxy_set_header Host $http_host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        location = /mcp { proxy_pass http://127.0.0.1:${port}; }
        location = /wallet-link { proxy_pass http://127.0.0.1:${port}; }
        location = /.well-known/oauth-protected-resource { proxy_pass http://127.0.0.1:${port}; }
        location = /.well-known/oauth-protected-resource/mcp { proxy_pass http://127.0.0.1:${port}; }
        location / { return 404; }
    }
    map $http_upgrade $connection_upgrade { default upgrade; '' close; }
}
`,marker);
    const proxy = spawn("nginx",["-p",root,"-c",config,"-g","daemon off;"],{stdio:"ignore"});
    const forward = route(tls);
    let counter=0, listener;
    async function start(settings,allowReturn) {
        await stop(listener);
        const file = root+"/listener-"+(++counter);
        const pairing = file+".owner";
        writeFileSync(file,JSON.stringify({...settings,port,allowReturn}),marker);
        listener = spawn(process.execPath,[bundle+"/wallet/agent/serve.mjs",file,pairing],
            {stdio:["ignore","pipe","ignore"],env:{PATH:process.env.PATH}});
        let ready = false;
        listener.stdout.on("data",()=>{ ready=true; });
        for (let i=0;!ready && i<200;i++) {
            assert(running(listener) && running(proxy));
            await pause(25);
        }
        assert(ready);
        assert.equal(statSync(pairing).mode & 0o777,0o600);
        const link = JSON.parse(readFileSync(pairing,"utf8"));
        assert.equal(link.bridge,"wss://"+host+"/wallet-link");
        assert.equal(link.walletBinding,settings.walletBinding);
        for (const suffix of ["","/mcp"]) {
            const response = await forward("https://"+host+"/.well-known/oauth-protected-resource"+suffix);
            assert.equal(response.status,200);
            const metadata = await response.json();
            assert.equal(metadata.resource,settings.resource);
            assert.deepEqual(metadata.authorization_servers,[settings.issuer]);
            assert.deepEqual(metadata.scopes_supported,allowReturn
                ? ["wallet:read","wallet:prepare","wallet:execute"] : ["wallet:read"]);
        }
        return link;
    }
    return {
        authority:loopback+":"+tls,forward,start,
        async close() { try { await stop(listener); } finally { await stop(proxy); } },
    };
}

export function pythonClient(input) {
    const child = spawn(process.env.CAS_MCP_PYTHON,["-sB","wallet/agent/test-return.py"],{
        stdio:["pipe","pipe","ignore"],timeout:45000,
        env:{PATH:process.env.PATH,PYTHONPATH:process.env.CAS_MCP_PYTHONPATH??""},
    });
    const done = once(child,"close");
    child.stdin.on("error",()=>{});
    const replies = createInterface({input:child.stdout})[Symbol.asyncIterator]();
    async function exchange(message) {
        child.stdin.write(message+"\n");
        const line = await replies.next();
        assert(!line.done);
        const reply = JSON.parse(line.value);
        if (Array.isArray(reply?.failed) && reply.failed.every(Number.isSafeInteger)) {
            console.error("Python fixture lines",reply.failed.join(","));
            throw Error("Python fixture failed");
        }
        return reply;
    }
    return {
        async ready() {assert.equal(await exchange(JSON.stringify(input)),"waiting");},
        async review() {
            const op = await exchange("review");
            assert.deepEqual(Object.keys(op),["operation_id"]);
            assert(/^[0-9a-f-]{36}$/.test(op.operation_id));
            return op;
        },
        async received() {assert.equal(await exchange("received"),"used");},
        async revoked() {
            child.stdin.end("revoked\n");
            assert.equal((await done)[0],0);
        },
        close() {return stop(child);},
    };
}
