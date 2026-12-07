"""Disposable HTTPS fixture verifying certificate and token roles."""
import hmac
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import ssl
import socket
import sys

root = Path(sys.argv[1])
operation = "00000000-0000-4000-8000-000000000001"


class Server(BaseHTTPRequestHandler):
    def authorized(self, role, filename):
        subject = self.connection.getpeercert().get("subject", ())
        token = (root / filename).read_text().strip()
        return (("commonName", f"cas-fixture-{role}"),) in subject and hmac.compare_digest(
            self.headers.get("Authorization", ""), f"Bearer {token}"
        )

    def do_GET(self):
        journal = root / "journal-socket"
        if self.path == "/private/cas/v1/recovery/ready" and journal.is_file():
            if not self.authorized("journal", "journal-token"):
                self.send_error(403)
                return
            connection = HTTPConnection("journal", timeout=3)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
                stream.settimeout(3)
                stream.connect(journal.read_text().strip())
                connection.sock = stream
                connection.request("GET", self.path, headers={
                    "Authorization": self.headers["Authorization"],
                })
                with connection.getresponse() as response:
                    if response.status == 200:
                        self.send_json(json.load(response))
                    else:
                        self.send_error(response.status)
            return
        if self.path == f"/private/cas/v1/quotes/{operation}/recovery":
            if not self.authorized("recovery", "recovery-token"):
                self.send_error(403)
                return
            self.send_json({
                "quote": {
                    "operation": operation, "quote": f"cas-{operation}",
                    "request": "synthetic-invoice", "payment_hash": "00" * 32,
                    "claim_pubkey": "synthetic-claim-key", "commitment": "11" * 32,
                },
                "settled_at": 1800000000,
                "issued": True,
            })
            return
        if self.path != "/private/cas/v1/keysets/active":
            self.send_error(404)
            return
        if not self.authorized("claimant", "token"):
            self.send_error(403)
            return
        self.send_json({
            "id": "009aa77b12345678", "unit": "sat", "input_fee_ppk": 100,
            "keys": {"1": "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"},
        })

    def do_PUT(self):
        self.send_error(409 if self.authorized("claimant", "token") else 403)

    def send_json(self, reply):
        raw = json.dumps(reply).encode()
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
