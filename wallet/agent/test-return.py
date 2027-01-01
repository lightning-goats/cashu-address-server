"""Python MCP return in the disposable gateway drill only.

The initial reader uses the SDK's 401 discovery. The later, explicit scope
request is a separate OAuth decision with a pre-registered public client.
The test parent models operator attendance. Only the opaque operation
result travels over the private test pipe. No authorization data leaves it.
"""
import asyncio
import json
import logging
import secrets
import socket
import ssl
import sys
import time
import traceback
from importlib.metadata import version
from urllib.parse import urlsplit
from uuid import uuid4

import httpx
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client
from oauthlib.oauth2 import WebApplicationClient

from test_loopback import Loopback

CALLBACK = "https://client.invalid/reader"
SCOPES = ["wallet:read", "wallet:prepare", "wallet:execute"]


async def authorize(http, config):
    resource, issuer = config["resource"], config["issuer"]
    response = await http.get(resource.removesuffix("/mcp") + "/.well-known/oauth-protected-resource/mcp")
    response.raise_for_status()
    metadata = response.json()
    assert metadata["resource"] == resource and metadata["authorization_servers"] == [issuer]
    assert metadata["scopes_supported"] == SCOPES
    response = await http.get(issuer + ".well-known/oauth-authorization-server")
    response.raise_for_status()
    server = response.json()
    assert server["issuer"] == issuer and "S256" in server["code_challenge_methods_supported"]
    assert server["authorization_endpoint"] == issuer + "approve" and server["token_endpoint"] == issuer + "token"
    oauth = WebApplicationClient(config["client"])
    state = secrets.token_urlsafe(32)
    verifier = oauth.create_code_verifier(64)
    target = oauth.prepare_request_uri(server["authorization_endpoint"], redirect_uri=CALLBACK, scope=SCOPES,
                                       code_challenge=oauth.create_code_challenge(verifier, "S256"),
                                       code_challenge_method="S256", state=state, resource=resource)
    consent = await http.get(target)
    assert consent.status_code == 302
    redirect = consent.headers["location"]
    assert urlsplit(redirect)._replace(query="").geturl() == CALLBACK
    fields = oauth.parse_request_uri_response(redirect, state=state)
    form = oauth.prepare_request_body(code=fields["code"], redirect_uri=CALLBACK, include_client_id=True,
                                      code_verifier=verifier, resource=resource)
    token = await http.post(server["token_endpoint"], content=form.encode(),
                            headers={"Content-Type": "application/x-www-form-urlencoded"})
    token.raise_for_status()
    issued = oauth.parse_request_body_response(token.text, scope=SCOPES)
    assert issued["token_type"] == "Bearer" and issued["scope"] == SCOPES
    http.headers["Authorization"] = "Bearer " + issued["access_token"]


def sync(message, expected):
    print(json.dumps(message), flush=True)
    assert sys.stdin.readline().strip() == expected


async def exercise(client, config):
    await client.initialize()
    names = {tool.name for tool in (await client.list_tools()).tools}
    assert names == {"wallet_info", "wallet_history", "wallet_balance", "wallet_receipt",
                     "payment_status", "prepare_payment", "execute_payment"}

    async def call(name, args=None):
        reply = await client.call_tool(name, args or {})
        assert not reply.isError
        assert reply.structuredContent == json.loads(reply.content[0].text)
        return reply.structuredContent

    async def denied(name, args):
        assert (await client.call_tool(name, args)).isError

    request = dict(request_id=str(uuid4()), address="first@lightning-goats.com", amount_sat=1)
    assert (await call("wallet_info"))["remaining_sat"] == 0
    await denied("prepare_payment", request)
    credit, = (await call("wallet_history"))["entries"]
    original = await call("wallet_receipt", {"operation_id": credit["operation_id"]})
    assert original["receipt_reference"] == config["reference"] and original["status"] == "credited"
    assert (original["amount_sat"], original["fee_sat"]) == (1, 0)
    balance = await call("wallet_balance")
    assert balance["spendable_sat"] == 1 and not balance["reserved_sat"] and not balance["pending_operation"]
    sync("waiting", "review")

    info = await call("wallet_info")
    assert info["remaining_sat"] == 1 and info["allowance"] == "ready" and info["maximum_fee_sat"] == 0
    await denied("prepare_payment", {**request, "amount_sat": 2})
    await denied("prepare_payment", {**request, "address": "other@example.invalid"})
    quote = await call("prepare_payment", request)
    assert quote == await call("prepare_payment", request)
    assert quote["status"] == "reviewed" and quote["method"] == "direct_cashu"
    assert quote["address"] == request["address"] and quote["amount_sat"] == 1
    assert (quote["debit_sat"], quote["expected_credit_sat"], quote["fee_sat"]) == (1, 1, 0)
    assert time.time() * 1000 < quote["expires_at_ms"] <= time.time() * 1000 + 60000
    op = {"operation_id": quote["operation_id"]}
    # The read tool excludes the destination and expiry. Check full terms
    # on prepare and the exact allowed projection on the status call.
    expected = {k: quote[k] for k in ("operation_id", "method", "amount_sat", "fee_sat", "status")}
    assert await call("payment_status", op) == expected
    assert (await call("wallet_info"))["allowance"] == "reviewed"
    sent = await call("execute_payment", op)
    assert sent["status"] in ("pending_collection", "redeemed")
    sync(op, "received")

    paid = await call("payment_status", op)
    assert paid["status"] == "redeemed" and paid["receipt_reference"] != config["reference"]
    assert paid == await call("execute_payment", op)
    assert (await call("wallet_info"))["remaining_sat"] == 0
    await denied("prepare_payment", {**request, "request_id": str(uuid4())})
    sync("used", "revoked")
    await denied("execute_payment", op)
    assert await call("payment_status", op) == paid
    assert (await call("wallet_info"))["remaining_sat"] == 0


async def main():
    assert __debug__ and not sys.stdin.isatty() and not sys.stdout.isatty()
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    assert version("mcp") == "1.26.0" and version("httpx") == "0.28.1" and version("oauthlib") == "3.3.1"
    config = json.loads(sys.stdin.readline())
    assert config["resource"] == "https://wallet-agent.example.invalid/mcp" and config["client"] == "fixture-app"
    url = urlsplit(config["url"])
    assert url.port and config["url"] == f"https://127.0.0.1:{url.port}/mcp"
    ctx = ssl.create_default_context(cafile=config["ca"])
    transport = Loopback(config, ctx)
    async with httpx.AsyncClient(transport=transport, trust_env=False, follow_redirects=False, timeout=8) as http:
        await authorize(http, config)
        assert transport.discovered
        async with streamable_http_client(config["resource"], http_client=http) as (rx, tx, _):
            async with ClientSession(rx, tx) as client:
                await exercise(client, config)


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    try:
        asyncio.run(main())
    except BaseException as exc:
        # Only fixed labels and source line numbers on the private pipe.
        while isinstance(exc, BaseExceptionGroup):
            exc = exc.exceptions[0]
        lines = [frame.lineno for frame in traceback.extract_tb(exc.__traceback__) if frame.filename == __file__]
        print(json.dumps({"failed": lines}), flush=True)
        sys.exit(1)
