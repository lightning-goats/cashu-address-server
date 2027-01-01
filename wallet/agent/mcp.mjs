// Private, stateless MCP resource server. Install separately from the public
// read-only service. Network termination and the authorization server are external.
import {createServer} from "node:http";
import {createHash} from "node:crypto";
import {createLocalJWKSet, jwtVerify} from "jose";
import {Server} from "@modelcontextprotocol/sdk/server/index.js";
import {StreamableHTTPServerTransport} from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import {CallToolRequestSchema, ListToolsRequestSchema} from "@modelcontextprotocol/sdk/types.js";
import {AccessError, permitted, validateCall, walletTools} from "../src/agent-tools.js";

export const readScope = "wallet:read";
const scopes = [readScope,"wallet:prepare","wallet:execute"];
const errorNames = new Set(["denied","unavailable","unknown_operation","review_required","reconcile"]);
const algorithms = ["ES256","EdDSA","RS256"];
const maxBody = 16384;

function https(value) {
    const url = new URL(value);
    if (url.protocol !== "https:" || url.username || url.password || url.hash || url.search ||
        url.href !== value) throw new Error("An exact HTTPS URL is required.");
    return url;
}

export function identity({issuer,resource,subject,clientId,walletBinding}) {
    if (typeof walletBinding !== "string" || !/^[0-9a-f]{64}$/.test(walletBinding) ||
        ![issuer,resource,subject,clientId].every(x => typeof x === "string" && x.length && x.length <= 512)) {
        throw new Error("Configure a single wallet, OAuth subject and client.");
    }
    return createHash("sha256").update(JSON.stringify([issuer,resource,subject,clientId,walletBinding])).digest("hex");
}

function authorizer(settings) {
    const {issuer,resource,subject,clientId,jwks} = settings;
    https(issuer);
    const principal = identity(settings);
    if (!Array.isArray(jwks?.keys) || !jwks.keys.length || jwks.keys.some(k =>
        !["RSA","EC","OKP"].includes(k.kty) || "d" in k || "k" in k || !k.kid ||
        (k.use && k.use !== "sig") || !algorithms.includes(k.alg))) {
        throw new Error("Expected only pinned public verification keys.");
    }
    const keys = createLocalJWKSet(jwks);
    return async header => {
        if (typeof header !== "string" || header.length > 8192 || !/^Bearer [\w.-]+$/.test(header)) {
            throw new AccessError("denied");
        }
        const {payload} = await jwtVerify(header.slice(7),keys,{
            issuer,subject,audience:resource,algorithms,typ:"at+jwt",
            requiredClaims:["exp","iat","sub","client_id","scope"],maxTokenAge:3600,
        });
        if (payload.client_id !== clientId || payload.aud !== resource ||
            !Number.isSafeInteger(payload.exp) || !Number.isSafeInteger(payload.iat) ||
            payload.exp <= payload.iat || payload.exp - payload.iat > 3600 ||
            typeof payload.scope !== "string") throw new AccessError("denied");
        const supported = settings.allowReturn === true ? scopes : [readScope];
        const granted = payload.scope.split(" ").filter(item => supported.includes(item));
        return {principal,scopes:granted,expires:payload.exp * 1000};
    };
}

function send(res,code,body) {
    res.writeHead(code,{"Content-Type":"application/json","Cache-Control":"no-store"});
    res.end(JSON.stringify(body));
}

function denied(res,metadata,status=401) {
    res.setHeader("WWW-Authenticate",'Bearer resource_metadata="'+metadata+'", scope="wallet:read"'+
        (status===403?', error="insufficient_scope"':""));
    return send(res,status,{error:"access_required"});
}

function toolFailure(code) {
    const error = errorNames.has(code) ? code : "unavailable";
    return {isError:true,content:[{type:"text",text:error}]};
}

async function handle(req,res,auth,call) {
    let bytes=0;
    const chunks=[];
    for await (const chunk of req) {
        bytes += chunk.length;
        if (bytes > maxBody) return send(res,413,{error:"too_large"});
        chunks.push(chunk);
    }
    let message;
    try {
        message = JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(Buffer.concat(chunks)));
    } catch {
        return send(res,400,{error:"invalid_message"});
    }
    if (!message || Array.isArray(message) || message.jsonrpc !== "2.0" ||
        !["initialize","notifications/initialized","ping","tools/list","tools/call"].includes(message.method) ||
        (message.method === "tools/call" && !(typeof message.id === "string" || Number.isSafeInteger(message.id)))) {
        return send(res,400,{jsonrpc:"2.0",id:null,error:{code:-32600,message:"Invalid request"}});
    }
    const mcp = new Server({name:"private-cashu-wallet",version:"1.0.0"},{capabilities:{tools:{}}});
    mcp.setRequestHandler(ListToolsRequestSchema,async () => ({
        tools:walletTools.filter(tool => permitted(tool,auth.scopes)),
    }));
    mcp.setRequestHandler(CallToolRequestSchema,async ({params}) => {
        const args = params.arguments ?? {};
        try {
            validateCall(params.name,args,auth.scopes);
            if (Date.now() >= auth.expires) return toolFailure("denied");
            // Never pass the request, HTTP headers, token, arbitrary metadata
            // or caller-supplied wallet identifiers through to the wallet.
            const result = await call({auth,name:params.name,args});
            return {content:[{type:"text",text:JSON.stringify(result)}],structuredContent:result};
        } catch (e) {
            return toolFailure(e instanceof AccessError ? e.message : "unavailable");
        }
    });
    const transport = new StreamableHTTPServerTransport({sessionIdGenerator:undefined,enableJsonResponse:true});
    res.once("close",() => {void mcp.close().catch(() => {});});
    await mcp.connect(transport);
    await transport.handleRequest(req,res,message);
}

export function privateServer(settings,call,server=createServer({maxHeaderSize:16384,requestTimeout:15000})) {
    const endpoint = https(settings.resource);
    if (endpoint.pathname !== "/mcp") throw new Error("The protected resource must end at /mcp.");
    const verify = authorizer(settings);
    const discovery = "/.well-known/oauth-protected-resource";
    const metadata = endpoint.origin + discovery;
    const allow = new Set(settings.browserOrigins ?? []);
    for (const origin of allow) if (https(origin+"/").origin !== origin) throw new Error("Invalid browser origin");
    server.on("request",async (req,res) => {
        res.setHeader("Cache-Control","no-store");
        res.setHeader("X-Content-Type-Options","nosniff");
        try {
            if (req.headers.host !== endpoint.host) return send(res,421,{error:"bad_host"});
            if (req.headers.origin !== undefined && !allow.has(req.headers.origin)) return send(res,403,{error:"denied"});
            const metadataPath = [discovery,discovery+"/mcp"].includes(req.url);
            if (req.headers.origin && (metadataPath || req.url === "/mcp")) {
                res.setHeader("Vary","Origin");
                res.setHeader("Access-Control-Allow-Origin",req.headers.origin);
                res.setHeader("Access-Control-Expose-Headers","WWW-Authenticate, MCP-Protocol-Version");
                if (req.method === "OPTIONS") {
                    const method = metadataPath ? "GET" : "POST";
                    if (req.headers["access-control-request-method"] !== method) return send(res,403,{error:"denied"});
                    res.setHeader("Access-Control-Allow-Methods",method);
                    res.setHeader("Access-Control-Allow-Headers","Authorization, Content-Type, MCP-Protocol-Version");
                    res.writeHead(204);
                    res.end();
                    return;
                }
            }
            if (req.method === "GET" && metadataPath) {
                return send(res,200,{resource:settings.resource,authorization_servers:[settings.issuer],
                    bearer_methods_supported:["header"],scopes_supported:settings.allowReturn === true ? scopes : [readScope]});
            }
            if (req.url !== "/mcp") return send(res,404,{error:"missing"});
            if (req.method !== "POST") {
                res.setHeader("Allow","POST");
                return send(res,405,{error:"method"});
            }
            let auth;
            try { auth = await verify(req.headers.authorization); } catch { return denied(res,metadata); }
            if (!auth.scopes.includes(readScope)) return denied(res,metadata,403);
            if (req.headers["content-type"]?.split(";")[0].trim().toLowerCase() !== "application/json" ||
                req.headers["content-encoding"]) return send(res,415,{error:"bad_type"});
            await handle(req,res,auth,call);
        } catch {
            if (!res.headersSent) send(res,503,{error:"unavailable"});
            else res.end();
        }
    });
    return server;
}
