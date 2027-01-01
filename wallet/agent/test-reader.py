"""Optional second MCP implementation. Isolated, synthetic frames only."""
import asyncio
import json
import logging
import ssl
import sys
from importlib.metadata import version
from urllib.parse import parse_qs, urlsplit

import httpx
from mcp import ClientSession
from mcp.client.auth import OAuthClientProvider
from mcp.shared.auth import OAuthClientInformationFull, OAuthClientMetadata
from mcp.client.streamable_http import streamable_http_client


CALLBACK = "https://client.invalid/reader"


class Loopback(httpx.AsyncHTTPTransport):
    """Preserve the advertised MCP resource while routing only to test listeners."""

    def __init__(self, config, ctx):
        super().__init__(verify=ctx, trust_env=False)
        self.destination = httpx.URL(config["url"])
        self.resource = config["resource"]
        self.issuer = config["issuer"]
        auth = urlsplit(self.issuer)
        assert auth.scheme == "https" and auth.hostname == "127.0.0.1" and auth.port
        assert self.issuer == f"https://127.0.0.1:{auth.port}/"
        assert self.resource in (config["url"], "https://wallet-agent.example.invalid/mcp")
        self.challenged = self.discovered = False

    async def handle_async_request(self, request):
        uri = str(request.url)
        if uri.startswith(self.issuer):
            assert "authorization" not in request.headers
            return await super().handle_async_request(request)
        assert uri == self.resource or uri in {
            self.resource.removesuffix("/mcp") + "/.well-known/oauth-protected-resource" + suffix
            for suffix in ("", "/mcp")
        }
        local = self.destination.copy_with(path=request.url.path)
        routed = httpx.Request(request.method, local, headers=request.headers, stream=request.stream,
                               extensions=request.extensions.copy())
        response = await super().handle_async_request(routed)
        if uri == self.resource and response.status_code == 401:
            self.challenged = True
        if uri != self.resource and response.status_code == 200:
            self.discovered = True
        return response


class Registration:
    def __init__(self, client_id, metadata):
        self.info = OAuthClientInformationFull(client_id=client_id, **metadata.model_dump())
        self.tokens = None

    async def get_client_info(self):
        return self.info

    async def set_client_info(self, _):
        raise AssertionError("Registration was already provided")

    async def get_tokens(self):
        return self.tokens

    async def set_tokens(self, tokens):
        assert tokens.scope == "wallet:read"
        self.tokens = tokens


def authorization(config, ctx):
    metadata = OAuthClientMetadata(redirect_uris=[CALLBACK], token_endpoint_auth_method="none",
                                   grant_types=["authorization_code"], response_types=["code"])
    result = None

    async def redirect(target):
        nonlocal result
        assert target.startswith(config["issuer"] + "approve?")
        async with httpx.AsyncClient(verify=ctx, trust_env=False, follow_redirects=False, timeout=8) as http:
            response = await http.get(target)
            assert response.status_code == 302
            returned = urlsplit(response.headers["location"])
            assert returned._replace(query="").geturl() == CALLBACK
            fields = parse_qs(returned.query, strict_parsing=True)
            result = fields["code"][0], fields["state"][0]

    async def callback():
        assert result is not None
        return result

    return OAuthClientProvider(server_url=config["resource"], client_metadata=metadata,
                               storage=Registration(config["client"], metadata),
                               redirect_handler=redirect, callback_handler=callback)


async def test():
    assert __debug__ and not sys.stdin.isatty()
    assert version("mcp") == "1.26.0" and version("httpx") == "0.28.1"
    fixture = json.load(sys.stdin)
    url = urlsplit(fixture["url"])
    assert url.scheme == "https" and url.hostname == "127.0.0.1" and url.port
    assert url.path == "/mcp" and not (url.username or url.password or url.query or url.fragment)
    ctx = ssl.create_default_context(cafile=fixture["ca"])
    if "issuer" in fixture:
        assert "reader" not in fixture
        transport = Loopback(fixture, ctx)
        options = dict(auth=authorization(fixture, ctx), transport=transport)
        endpoint = fixture["resource"]
    else:
        # Retain the original isolated token-verification control.
        transport = None
        options = dict(headers={"Authorization": "Bearer " + fixture["reader"]})
        endpoint = fixture["url"]
    async with httpx.AsyncClient(
        **options, trust_env=False, follow_redirects=False, verify=ctx, timeout=10,
    ) as http:
        async with streamable_http_client(endpoint, http_client=http) as (rx, tx, _):
            async with ClientSession(rx, tx) as client:
                await client.initialize()
                if transport:
                    assert transport.challenged and transport.discovered
                assert {tool.name for tool in (await client.list_tools()).tools} == {
                    "wallet_info", "wallet_history", "wallet_balance",
                    "wallet_receipt", "payment_status",
                }

                async def read(name, **args):
                    result = await client.call_tool(name, args)
                    assert not result.isError
                    assert result.structuredContent == json.loads(result.content[0].text)
                    return result.structuredContent

                assert (await read("wallet_info"))["remaining_sat"] == 0
                balance = await read("wallet_balance")
                assert balance["zero_rate_ready"] and balance["spendable_sat"] == 1
                assert balance["reserved_sat"] == 0 and not balance["pending_operation"]
                entries = (await read("wallet_history"))["entries"]
                incoming = [e for e in entries if e["direction"] == "received" and e["amount_sat"] == 1]
                assert len(incoming) == fixture["count"]
                matches = [e for e in incoming if e["receipt_reference"] == fixture["reference"]]
                assert len(matches) == 1
                entry = await read("wallet_receipt", operation_id=matches[0]["operation_id"])
                assert entry["status"] == "credited" and entry["method"] == "direct_cashu"
                assert entry["receipt_reference"] == fixture["reference"]
                assert entry["amount_sat"] == 1 and entry["fee_sat"] == 0
                refused = await client.call_tool("execute_payment", {"operation_id": matches[0]["operation_id"]})
                assert refused.isError


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    try:
        asyncio.run(asyncio.wait_for(test(), timeout=20))
    except BaseException:
        # Keep authorization and tool results out of logs even on failures.
        sys.exit(1)
