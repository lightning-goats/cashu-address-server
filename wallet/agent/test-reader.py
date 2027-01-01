"""Optional second MCP implementation. Isolated, synthetic frames only."""
import asyncio
import json
import logging
import ssl
import sys
from importlib.metadata import version
from urllib.parse import urlsplit

import httpx
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client


async def test():
    assert __debug__ and not sys.stdin.isatty()
    assert version("mcp") == "1.26.0" and version("httpx") == "0.28.1"
    fixture = json.load(sys.stdin)
    url = urlsplit(fixture["url"])
    assert url.scheme == "https" and url.hostname == "127.0.0.1" and url.port
    assert url.path == "/mcp" and not (url.username or url.password or url.query or url.fragment)
    ctx = ssl.create_default_context(cafile=fixture["ca"])
    async with httpx.AsyncClient(
        headers={"Authorization": "Bearer " + fixture["reader"]},
        trust_env=False, follow_redirects=False, verify=ctx, timeout=10,
    ) as http:
        async with streamable_http_client(fixture["url"], http_client=http) as (rx, tx, _):
            async with ClientSession(rx, tx) as client:
                await client.initialize()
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
