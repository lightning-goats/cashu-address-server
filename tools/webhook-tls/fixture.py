"""Disposable TLS receiver for the pinned webhook request path."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import sys


class Fixture(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path == "/redirect":
            self.send_response(307)
            self.send_header("Location", "/events")
            self.end_headers()
            return
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        expected = {
            "Idempotency-Key": "first-event",
            "X-CAS-Webhook-Key": "fixture-key",
            "X-CAS-Webhook-Timestamp": "1800000000",
            "X-CAS-Webhook-Signature": "fixture-signature",
        }
        accepted = (
            self.path == "/events"
            and body == b'{"version":1}'
            and all(self.headers.get(name) == value for name, value in expected.items())
        )
        self.send_response(202 if accepted else 400)
        self.end_headers()

    def log_message(self, *_):
        pass


root = Path(sys.argv[1])
with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(root / "server.crt", root / "server.key")
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    (root / "port").write_text(str(server.server_port))
    server.serve_forever()
