// Shared by the private transport and the wallet. No tool can create an
// allowance, select a different wallet, expose a token, or authorize a route.
const id = {type:"string", pattern:"^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$"};
const address = {type:"string",minLength:3,maxLength:254,pattern:"^[a-z0-9_-]{1,63}@[a-z0-9.-]+$"};
const amount_sat = {type:"integer",const:1};
const tools = [
    ["wallet_info","Check Direct Cashu allowance. On expired or stale_review stop and request fresh local approval.",{}],
    ["wallet_balance","Verify zero-rate spendable, reserved, pending and other sats.",{}],
    ["wallet_history","List up to 20 recent Direct Cashu entries for this wallet.",{}],
    ["wallet_receipt","Look up a local credit. Privately match its receipt_reference to the sender's exact transfer. Amount alone cannot identify it.",{operation_id:id}],
    ["payment_status","Look up a reviewed or committed outgoing operation. A relay acknowledgment does not prove credit.",{operation_id:id}],
    ["prepare_payment","Review an internal Direct Cashu payment. Use a new UUID for a new request. No funds move.",{request_id:id,address,amount_sat},"wallet:prepare"],
    ["execute_payment","Commit the exact reviewed operation once. If interrupted, reuse the same operation ID.",{operation_id:id},"wallet:execute"],
];

export const walletTools = tools.map(([name,description,properties,scope="wallet:read"]) => ({
    name, description,
    inputSchema:{type:"object", properties, required:Object.keys(properties), additionalProperties:false},
    annotations:{readOnlyHint:scope === "wallet:read", destructiveHint:name === "execute_payment",
        idempotentHint:true, openWorldHint:true},
    securitySchemes:[{type:"oauth2", scopes:[...new Set(["wallet:read",scope])]}],
}));

export class AccessError extends Error {}

export function requireAccess(ok, code="denied") {
    if (!ok) throw new AccessError(code);
}

export function permitted(tool, scopes) {
    return Array.isArray(scopes) && tool.securitySchemes[0].scopes.every(scope => scopes.includes(scope));
}

export function validateCall(name, args, scopes) {
    const tool = walletTools.find(t => t.name === name);
    requireAccess(tool && permitted(tool,scopes));
    requireAccess(args && typeof args === "object" && !Array.isArray(args) &&
        Object.keys(args).length === tool.inputSchema.required.length);
    for (const [field,schema] of Object.entries(tool.inputSchema.properties)) {
        const value = args[field];
        requireAccess(Object.hasOwn(args,field) && (schema.type === "integer"
            ? value === schema.const
            : typeof value === "string" && value.length <= (schema.maxLength ?? 36) &&
                value.length >= (schema.minLength ?? 36) && new RegExp(schema.pattern).test(value)));
    }
}
