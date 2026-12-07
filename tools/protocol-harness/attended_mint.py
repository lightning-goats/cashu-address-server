"""Keep the disposable mint fixture available during an attended wallet test."""

from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from queue import Empty, Queue
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

from coincurve import PrivateKey
import httpx

from application_mint import Adapter, background, fixture_credentials, prepare_mint_support, private_adapter
from direct_issuance import FEE_PPK
from mint_acceptance import Fixture, TEST_SIGNER, start_mint


def report(**fields):
    print(json.dumps(fields, sort_keys=True), flush=True)


class WalletMint(BaseHTTPRequestHandler):
    """Forward only the receiving wallet's public NUT routes to the fixture socket."""

    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path in ("/v1/info", "/v1/keys", "/v1/keysets") or re.fullmatch(
            r"/v1/keys/[a-f0-9]{16,66}", self.path
        ):
            self.forward()
        else:
            self.send_error(404)

    def do_POST(self):
        if self.path not in ("/v1/checkstate", "/v1/restore", "/v1/swap"):
            self.send_error(404)
            return
        try:
            size = int(self.headers.get("Content-Length", "0"))
        except ValueError:
            self.send_error(400)
            return
        if not 0 < size <= 131_072:
            self.send_error(413)
            return
        self.forward(self.rfile.read(size))

    def forward(self, content=None):
        try:
            response = self.server.mint.request(
                self.command, self.path, content=content,
                headers={"Content-Type": "application/json"} if content is not None else {},
            )
        except httpx.RequestError:
            self.send_error(503)
            return
        self.send_response(response.status_code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(response.content)))
        self.end_headers()
        self.wfile.write(response.content)

    def setup(self):
        self.request.settimeout(10)
        super().setup()


class AttendedAdapter(Adapter):
    def pending(self):
        known = {quote["payment_hash"] for _, quote in self.server.quotes.values()}
        return known - self.server.settled_at.keys()

    def create_quote(self, operation, raw):
        reply = super().create_quote(operation, raw)
        if reply[1] == 200:
            report(pending_fixture_invoices=len(self.pending()))
        return reply

    def record_fixture_settlement(self):
        try:
            expected = self.server.settlement_requests.get_nowait()
        except Empty:
            return
        pending = self.pending()
        if len(pending) != expected:
            report(settlement_refused=True, expected=expected, pending_fixture_invoices=len(pending))
            return
        settled_at = int(time.time())
        for payment_hash in pending:
            self.server.settled_at[payment_hash] = settled_at
            self.server.reserve.paid.add(payment_hash)
        report(settled_fixture_invoices=len(pending))


def stop_process(process):
    if process.poll() is None:
        process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def start_journal(binary, root, stack):
    environment = {
        **os.environ,
        "CREDENTIALS_DIRECTORY": str(root),
        "CAS_JOURNAL_ENDPOINT": str(root / "journal.sock"),
        "CAS_RECOVERY_DIRECTORY": str(root / "journal"),
    }
    log = stack.enter_context((root / "journal.log").open("ab"))
    process = subprocess.Popen([binary, "journal"], env=environment, stdout=log, stderr=log)
    stack.callback(stop_process, process)
    deadline = time.monotonic() + 5
    while not (root / "journal.sock").is_socket():
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError("disposable journal failed to start")
        time.sleep(0.05)


def claimant_credentials(root):
    directory = root / "claimant-credentials"
    directory.mkdir(mode=0o700)
    for name, fixture in {
        "mint-ca": "ca.crt", "mint-client": "claimant.pem", "mint-token": "token",
        "journal-ca": "ca.crt", "journal-client": "journal.pem", "journal-token": "journal-token",
    }.items():
        (directory / name).symlink_to(root / fixture)
    return directory


@contextmanager
def fixture(support, binary, port):
    os.umask(0o077)
    prepare_mint_support(support)
    with TemporaryDirectory(prefix="cas-attended-") as raw, ExitStack() as stack:
        root = Path(raw)
        fixture_credentials(root)
        start_journal(binary, root, stack)
        reserve = stack.enter_context(Fixture(root / "reserve.sock"))
        stack.enter_context(background(reserve))
        mint_root = root / "mint"
        mint_root.mkdir()
        try:
            process, mint = start_mint(
                mint_root, root / "mint.sock", root / "reserve.sock", root, input_fee_ppk=FEE_PPK,
            )
        except RuntimeError:
            raise RuntimeError("disposable attended mint failed to start") from None
        stack.callback(stop_process, process)
        stack.callback(mint.close)
        adapter = stack.enter_context(private_adapter(root, mint, reserve, AttendedAdapter))
        adapter.settlement_requests = Queue(maxsize=1)
        wallet = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", port), WalletMint))
        wallet.mint = mint
        stack.enter_context(background(wallet))
        private_origin = f"https://127.0.0.1:{adapter.server_port}/"
        yield adapter, dict(
            wallet_upstream=f"http://127.0.0.1:{wallet.server_port}/",
            CAS_MINT_PRIVATE_ORIGIN=private_origin,
            CAS_JOURNAL_ORIGIN=private_origin,
            CAS_INVOICE_KEY=PrivateKey(bytes.fromhex(TEST_SIGNER)).public_key.format().hex(),
            claimant_provider_credentials=str(claimant_credentials(root)),
            settlement="simulated",
        )


def run(support, binary, port, mode):
    with fixture(support, binary, port) as (adapter, config):
        if mode == "--attended-smoke":
            import traceback

            from attended_mint_smoke import smoke

            try:
                smoke(adapter, config)
            except AssertionError as error:
                frame = traceback.extract_tb(error.__traceback__, limit=-1)[-1]
                raise SystemExit(f"Attended fixture assertion failed at {Path(frame.filename).name}:{frame.lineno}.") from None
            return
        report(**config)
        operator_commands(adapter)


def operator_commands(adapter):
    for raw in sys.stdin:
        command = raw.strip()
        if command == "quit":
            break
        match = re.fullmatch(r"settle ([1-8])", command)
        if not match or not adapter.settlement_requests.empty():
            report(error="use settle COUNT for 1–8 pending fixture invoices, or quit")
            continue
        adapter.settlement_requests.put_nowait(int(match[1]))
        report(settlement_queued=True)


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]), int(sys.argv[3]), sys.argv[4])
