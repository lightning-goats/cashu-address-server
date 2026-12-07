"""Disposable HTTPS fixture requiring a claimant certificate and role token."""
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import ssl
import sys

root = Path(sys.argv[1])


class Server(BaseHTTPRequestHandler):
    def do_GET(self):
        subject = self.connection.getpeercert().get("subject", ())
        token = (root / "token").read_text().strip()
        if (("commonName", "cas-fixture-claimant"),) not in subject or not hmac.compare_digest(
            self.headers.get("Authorization", ""), f"Bearer {token}"
        ):
            self.send_error(403)
            return
        if self.path != "/private/cas/v1/keysets/active":
            self.send_error(404)
            return
        raw = json.dumps({
            "id": "009aa77b12345678", "unit": "sat", "input_fee_ppk": 100,
            "keys": {"1": "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"},
        }).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, *args):
        pass


with ThreadingHTTPServer(("127.0.0.1", 0), Server) as server:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.verify_mode = ssl.CERT_REQUIRED
    context.load_cert_chain(root / "server.crt", root / "server.key")
    context.load_verify_locations(root / "ca.crt")
    server.socket = context.wrap_socket(server.socket, server_side=True)
    (root / "port").write_text(str(server.server_port))
    server.serve_forever()
