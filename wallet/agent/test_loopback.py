"""Route the disposable MCP resource to loopback without changing its identity."""
from urllib.parse import urlsplit

import httpx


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
        extensions = request.extensions.copy()
        if request.url.host == "wallet-agent.example.invalid":
            extensions["sni_hostname"] = request.url.host
        routed = httpx.Request(request.method, local, headers=request.headers, stream=request.stream,
                               extensions=extensions)
        response = await super().handle_async_request(routed)
        if uri == self.resource and response.status_code == 401:
            self.challenged = True
        if uri != self.resource and response.status_code == 200:
            self.discovered = True
        return response
