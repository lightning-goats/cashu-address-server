"""Exercise the staging vhosts on a disposable TLS listener."""

from contextlib import ExitStack, closing
from http.client import HTTPResponse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time


PROJECT = Path(__file__).resolve().parents[2]
MINT = "mint.example.test"
RELAY = "relay.example.test"
OTHER = "existing.example.test"
RECIPIENT = "c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5"


class MintStub(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, received):
        payload = json.dumps({
            "path": self.path, "host": self.headers["Host"],
            "scheme": self.headers["X-Forwarded-Proto"],
            "credentials": ("Authorization" in self.headers or "Cookie" in self.headers),
            "received": received,
        }).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        self.reply(None)

    def do_POST(self):
        self.reply(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=10)


def certificates(root):
    certs = root / "certs"
    mint = certs / MINT
    mint.mkdir(mode=0o700, parents=True)
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-days", "1", "-subj", f"/CN={MINT}",
        "-addext", f"subjectAltName=DNS:{MINT},DNS:{RELAY},DNS:{OTHER}",
        "-addext", "keyUsage=critical,digitalSignature,keyCertSign",
        "-keyout", mint / "privkey.pem", "-out", mint / "fullchain.pem",
    ], check=True, capture_output=True)
    (certs / RELAY).symlink_to(mint, target_is_directory=True)
    return certs


def tls_connection(context, port, hostname, address):
    loopback = "::1" if ":" in address else "127.0.0.1"
    tcp = socket.create_connection((loopback, port), timeout=5, source_address=(address, 0))
    return context.wrap_socket(tcp, server_hostname=hostname)


def request(context, port, host, path, *, method="GET", body=b"", sni=None, address="127.0.0.1"):
    with tls_connection(context, port, sni or host, address) as conn:
        headers = (
            f"{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {len(body)}\r\n"
            "Content-Type: application/json\r\nConnection: close\r\n"
            "Authorization: Bearer fixture\r\nCookie: fixture=1\r\n\r\n"
        )
        conn.sendall(headers.encode("ascii") + body)
        with HTTPResponse(conn) as response:
            response.begin()
            return response.status, response.read()


def websocket(context, port, *, address="127.0.0.1", expected=101):
    with tls_connection(context, port, RELAY, address) as conn, conn.makefile("rb") as wire:
        key = "dGhlIHNhbXBsZSBub25jZQ=="
        conn.sendall((
            f"GET / HTTP/1.1\r\nHost: {RELAY}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n"
        ).encode("ascii"))
        status = wire.readline()
        assert status.startswith(f"HTTP/1.1 {expected} ".encode("ascii")), status
        if expected != 101:
            return
        headers = {}
        while (line := wire.readline()) not in (b"", b"\r\n"):
            name, _, value = line.partition(b":")
            headers[name.lower()] = value.strip()
        accept = b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        assert headers.get(b"sec-websocket-accept") == accept
        subscription = json.dumps(["REQ", "linked", {"kinds": [1059], "#p": [RECIPIENT]}]).encode()
        assert len(subscription) < 126
        mask = os.urandom(4)
        masked = bytes(value ^ mask[index % 4] for index, value in enumerate(subscription))
        conn.sendall(bytes([0x81, 0x80 | len(subscription)]) + mask + masked)
        opcode, size = wire.read(2)
        assert opcode == 0x81 and size < 126
        assert json.loads(wire.read(size)) == ["EOSE", "linked"]


def main(relay_binary):
    with TemporaryDirectory(prefix="cas-wallet-ingress-") as raw, ExitStack() as stack:
        root = Path(raw)
        certs = certificates(root)
        context = ssl.create_default_context(cafile=certs / MINT / "fullchain.pem")
        with closing(socket.socket()) as allocator:
            allocator.bind(("127.0.0.1", 0))
            port = allocator.getsockname()[1]
        mint = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), MintStub))
        thread = threading.Thread(target=mint.serve_forever, daemon=True)
        thread.start()
        stack.callback(thread.join, 5)
        stack.callback(mint.shutdown)
        relay = subprocess.Popen(
            [relay_binary, "0", "https://mint.example.com", "wss://relay.example.com",
             PROJECT / "tests/fixtures/android-locked.txt"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        )
        stack.callback(stop, relay)
        relay_port = json.loads(relay.stdout.readline())["listening_port"]
        renderer = [
            sys.executable, PROJECT / "deploy/ingress/render-wallet-staging.py", MINT, RELAY,
            "--certificate-root", certs, "--allow", "127.0.0.1/32", "--allow", "::1/128",
            "--listen-ip", "127.0.0.1", "--listen-ip", "::1", "--tls-port", str(port),
            "--mint-port", str(mint.server_port), "--relay-port", str(relay_port),
        ]
        for option in (["--allow", "0.0.0.0/999"], ["--allow", "::/0"], ["--relay-port", str(mint.server_port)]):
            invalid = subprocess.run([*renderer, *option], capture_output=True, check=False)
            assert invalid.returncode != 0 and not invalid.stdout
        with (root / "wallet-vhosts.conf").open("w") as rendered:
            subprocess.run(renderer, stdout=rendered, check=True)
        config = root / "nginx.conf"
        config.write_text(f"""
worker_processes 1;
pid {root}/nginx.pid;
error_log {root}/error.log;
events {{ worker_connections 32; }}
http {{
    access_log off;
    client_body_temp_path {root}/body;
    proxy_temp_path {root}/proxy;
    include {root}/wallet-vhosts.conf;
    server {{
        listen 127.0.0.1:{port} ssl;
        server_name {OTHER};
        ssl_certificate {certs}/{MINT}/fullchain.pem;
        ssl_certificate_key {certs}/{MINT}/privkey.pem;
        location = /existing {{ return 200 "existing fixture"; }}
    }}
}}
""")
        command = ["nginx", "-p", root, "-c", config]
        subprocess.run([*command, "-t"], check=True)
        nginx = subprocess.Popen([*command, "-g", "daemon off;"])
        stack.callback(stop, nginx)
        for _ in range(50):
            try:
                response = request(context, port, MINT, "/v1/info")
                break
            except ConnectionRefusedError:
                time.sleep(0.1)
        else:
            raise AssertionError("the disposable TLS ingress did not start")
        assert response[0] == 200
        assert json.loads(response[1]) == {
            "path": "/v1/info", "host": MINT, "scheme": "https", "credentials": False, "received": None,
        }
        state_request = json.dumps({"Ys": ["synthetic-probe"]}).encode()
        status, response = request(context, port, MINT, "/v1/checkstate", method="POST", body=state_request)
        assert status == 200 and json.loads(response)["received"] == json.loads(state_request)
        assert request(context, port, MINT, "/v1/info", address="::1")[0] == 200
        assert request(context, port, OTHER, "/existing") == (200, b"existing fixture")
        for path in ("/private/cas/v1/keysets/active", "/private/cas/v1/recovery/ready", "/v1/mint/quote/bolt11/fixture"):
            assert request(context, port, MINT, path)[0] == 404
        for path in ("/v1/mint/bolt11", "/v1/melt/bolt11"):
            assert request(context, port, MINT, path, method="POST")[0] == 404
        assert request(context, port, MINT, "/v1/checkstate")[0] == 405
        assert request(context, port, MINT, "/v1/info", address="127.0.0.2")[0] == 403
        assert request(context, port, MINT, "/v1/info", sni=RELAY)[0] == 421
        assert request(context, port, RELAY, "/")[0] == 426
        assert request(context, port, RELAY, "/v1/info")[0] == 404
        websocket(context, port, address="127.0.0.2", expected=403)
        websocket(context, port, address="::1")
        relay.stdin.write("quit\n")
        relay.stdin.flush()
        assert relay.wait(timeout=5) == 0
    print("Wallet staging TLS ingress verified mint routes, a real relay subscription, source restrictions, and isolation from private interfaces.")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
