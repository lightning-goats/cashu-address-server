"""Disposable HTTPS fixture verifying certificate and token roles."""
import hmac
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import ssl
import socket
import sys
import time
from uuid import UUID

root = Path(sys.argv[1])
operation = "00000000-0000-4000-8000-000000000001"
merchant_path = "/private/cas-merchant/v1/orders/"
merchant_orders = {}


class Server(BaseHTTPRequestHandler):
    def authorized(self, role, filename):
        subject = self.connection.getpeercert().get("subject", ())
        token = (root / filename).read_text().strip()
        return (("commonName", f"cas-fixture-{role}"),) in subject and hmac.compare_digest(
            self.headers.get("Authorization", ""), f"Bearer {token}"
        )

    def do_GET(self):
        if self.path.startswith(merchant_path):
            self.merchant_order()
            return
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
        if self.path.startswith(merchant_path):
            self.merchant_order()
            return
        self.send_error(409 if self.authorized("claimant", "token") else 403)

    def merchant_order(self):
        if not self.authorized("merchant", "merchant-token"):
            self.send_error(403)
            return
        order_id = self.path.removeprefix(merchant_path)
        try:
            if str(UUID(order_id)) != order_id:
                raise ValueError
            if self.command == "PUT":
                size = int(self.headers.get("Content-Length", "0"))
                if not 0 < size <= 1024:
                    raise ValueError
                terms = json.loads(self.rfile.read(size))
                if (terms["operation"] != order_id or terms["rail"] != "cashu"
                        or terms["amount_sat"] != 1000 or terms["expires_unix"] <= int(time.time())):
                    raise ValueError
                if merchant_orders.setdefault(order_id, terms) != terms:
                    self.send_error(409)
                    return
        except (ValueError, KeyError, TypeError):
            self.send_error(400)
            return
        if order_id not in merchant_orders:
            self.send_error(404)
            return
        reply = {
            "operation": order_id, "rail": "cashu", "amount_sat": 1000,
            "checkout_ref": UUID(order_id).hex * 2,
        }
        if self.command == "PUT":
            reply["payload"] = f"https://checkout.example.com/checkout/{order_id}"
        else:
            reply["final_payment"] = None
            settled = root / "merchant-settled-unix"
            if settled.is_file():
                reply["final_payment"] = {
                    "kind": "cashu_redeemed",
                    "redemption_id": "de" * 32,
                    "paid_unix": int(settled.read_text()),
                }
            (root / "merchant-polled").touch()
        self.send_json(reply)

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
