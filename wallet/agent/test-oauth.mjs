// OAuth server double for the disposable HTTPS trial only. Pre-registered
// public client. No real users, token persistence, external URLs or handlers.
import assert from "node:assert/strict";
import {createHash, randomUUID} from "node:crypto";
import {once} from "node:events";
import {createServer} from "node:https";
import {Client} from "@modelcontextprotocol/sdk/client/index.js";
import {StreamableHTTPClientTransport} from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import {auth, UnauthorizedError} from "@modelcontextprotocol/sdk/client/auth.js";

const callback = "https://client.invalid/return";
const readerCallback = "https://client.invalid/reader";
const read = "wallet:read";
const write = "wallet:read wallet:prepare wallet:execute";
const s256 = value => createHash("sha256").update(value).digest("base64url");

export async function authorizationFixture(tls, localFetch, resource, clientId, issue) {
    const server = createServer(tls);
    server.listen(0,"127.0.0.1");
    await once(server,"listening");
    const origin = "https://127.0.0.1:"+server.address().port;
    const issuer = origin+"/";
    const resourceOrigin = new URL(resource).origin;
    assert.notEqual(origin,resourceOrigin);
    let independentScope, readerCount = 0;
    const codes = new Map();
    const observations = {discovery:0,consents:[],exchanges:[]};
    const approved = new Set();
    const metadata = {
        issuer,authorization_endpoint:issuer+"approve",token_endpoint:issuer+"token",
        response_types_supported:["code"],grant_types_supported:["authorization_code"],
        token_endpoint_auth_methods_supported:["none"],code_challenge_methods_supported:["S256"],
        scopes_supported:write.split(" "),
    };
    server.on("request",async(req,res)=>{
        const json = (code,value) => {
            res.writeHead(code,{"Content-Type":"application/json","Cache-Control":"no-store"});
            res.end(JSON.stringify(value));
        };
        try {
            assert(!req.headers.authorization && !req.headers.cookie);
            const url = new URL(req.url,issuer);
            assert.equal(url.origin,origin);
            if (req.method==="GET" && url.pathname==="/.well-known/oauth-authorization-server") {
                observations.discovery++;
                return json(200,metadata);
            }
            const check = (form,name,value) => assert.deepEqual(form.getAll(name),[value]);
            if (req.method==="GET" && url.pathname==="/approve") {
                const form = url.searchParams;
                check(form,"response_type","code");
                check(form,"client_id",clientId);
                const independent = form.get("redirect_uri")===readerCallback;
                const target = independent ? readerCallback : callback;
                check(form,"redirect_uri",target);
                check(form,"resource",resource);
                check(form,"code_challenge_method","S256");
                const challenge = form.get("code_challenge");
                const state = form.get("state");
                const scope = form.get("scope");
                assert(/^[a-zA-Z0-9_-]{43}$/.test(challenge));
                // Synthetic attended approval, one scope decision per state.
                if (independent) {
                    assert(independentScope && scope===independentScope && state);
                    independentScope=undefined;
                } else assert(approved.delete(JSON.stringify([state,scope])));
                const code = randomUUID();
                codes.set(code,{challenge,scope,target,independent});
                const redirect = new URL(target);
                redirect.searchParams.set("code",code);
                redirect.searchParams.set("state",state);
                if (!independent || scope===write) observations.consents.push(scope);
                res.writeHead(302,{"Location":redirect.href,"Cache-Control":"no-store"});
                return res.end();
            }
            if (req.method==="POST" && url.pathname==="/token") {
                assert(req.headers["content-type"]?.startsWith("application/x-www-form-urlencoded"));
                const chunks=[];
                for await (const chunk of req) chunks.push(chunk);
                const form = new URLSearchParams(Buffer.concat(chunks).toString("utf8"));
                const code = form.get("code");
                const consent = codes.get(code);
                assert(consent && codes.delete(code));
                check(form,"grant_type","authorization_code");
                check(form,"client_id",clientId);
                check(form,"redirect_uri",consent.target);
                check(form,"resource",resource);
                assert(!form.has("client_secret"));
                assert(s256(form.get("code_verifier"))===consent.challenge);
                if (consent.independent && consent.scope===read) readerCount++;
                else observations.exchanges.push(consent.scope);
                return json(200,{token_type:"Bearer",access_token:await issue(consent.scope),
                    expires_in:1800,scope:consent.scope});
            }
            json(404,{error:"missing"});
        } catch { json(400,{error:"invalid_request"}); }
    });

    async function connect(scope) {
        assert(scope===read || scope===write);
        const state = randomUUID();
        let tokens, verifier, request;
        let challenged=false, discovered=false;
        const fetch = async (input,init={}) => {
            const url = new URL(input instanceof Request ? input.url : input);
            assert(url.origin===resourceOrigin || url.origin===origin);
            const response = await localFetch(input,{...init,redirect:"error"});
            if (url.href===resource && response.status===401) challenged=true;
            if (url.origin===resourceOrigin && url.pathname.startsWith("/.well-known/oauth-protected-resource")
                && response.status===200) discovered=true;
            return response;
        };
        const provider = {
            redirectUrl:callback,
            clientMetadata:{redirect_uris:[callback],response_types:["code"],grant_types:["authorization_code"],
                token_endpoint_auth_method:"none"},
            clientInformation:()=>({client_id:clientId,token_endpoint_auth_method:"none",issuer}),
            tokens:()=>tokens,
            saveTokens:value=>{ tokens=value; },
            state:()=>state,
            saveCodeVerifier:value=>{ verifier=value; },
            codeVerifier:()=>verifier,
            redirectToAuthorization:url=>{ request=url; },
        };
        const serverUrl = new URL(resource);
        const transport = () => new StreamableHTTPClientTransport(serverUrl,{authProvider:provider,fetch});
        const fresh = transport();
        if (scope===read) {
            // Let the unmodified client discover the protected resource from its first 401.
            const first = new Client({name:"unpaired-fixture",version:"1.0"});
            try { await assert.rejects(first.connect(fresh),UnauthorizedError); }
            finally { await first.close(); }
            assert(challenged);
        } else {
            // The initial read challenge must never implicitly expand to spend.
            assert.deepEqual(observations.exchanges,[read]);
            assert.equal(await auth(provider,{serverUrl,scope,fetchFn:fetch}),"REDIRECT");
        }
        assert(discovered && !tokens && verifier && request?.href.startsWith(metadata.authorization_endpoint+"?"));
        assert.equal(request.searchParams.get("scope"),scope);
        approved.add(JSON.stringify([state,scope]));
        // Follow no redirects. Only inspect the synthetic registered return locally.
        const consent = await localFetch(request,{redirect:"manual"});
        assert.equal(consent.status,302);
        const result = new URL(consent.headers.get("location"));
        assert(result.origin+result.pathname===callback && result.searchParams.get("state")===state);
        await fresh.finishAuth(result.searchParams.get("code"));
        verifier=undefined;
        assert(tokens?.scope===scope && tokens.issuer===issuer && !codes.size && !approved.size);
        const client = new Client({name:"authorized-fixture",version:"1.0"});
        await client.connect(transport());
        return client;
    }
    return {
        issuer,connect,
        approveReader() {
            assert(!independentScope && codes.size===0);
            const start = readerCount;
            independentScope = read;
            return () => assert(!independentScope && codes.size===0 && readerCount===start+1);
        },
        approvePythonReturn() {
            assert(!independentScope && codes.size===0 && readerCount===1);
            assert.deepEqual(observations.exchanges,[read]);
            independentScope = write;
        },
        verify() {
            assert(!independentScope && codes.size===0);
            assert(observations.discovery>=2);
            assert.deepEqual(observations.consents,[read,write]);
            assert.deepEqual(observations.exchanges,[read,write]);
            console.log("PASS SDK 401 discovery, HTTPS resource, pre-registered client, separate read and return consent, S256 and exact audience");
        },
        close() {server.closeAllConnections();server.close();},
    };
}
