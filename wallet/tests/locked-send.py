"""Run the browser-only locked-send fixture against the pinned issuer."""
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
from threading import Thread

import bolt11

from attended_mint import WalletMint, fixture_credentials, start_fixture_mint, stop_process
from mint_acceptance import Fixture, encode_outputs, expect, new_outputs, proof

root, runtime, bundle, browser = map(Path, sys.argv[1:])


class FixtureWallet(WalletMint):
    def do_GET(self):
        if self.path == "/":
            data = b'<!doctype html><title>Locked send core fixture</title><script src="/fixture.js"></script>'
            content_type = "text/html"
        elif self.path == "/fixture.js":
            data = bundle.read_bytes()
            content_type = "text/javascript"
        else:
            return super().do_GET()
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def serve(stack, server):
    worker = Thread(target=server.serve_forever, daemon=True)
    worker.start()
    stack.callback(worker.join, 5)
    stack.callback(server.shutdown)


with ExitStack() as stack:
    session = root / "session"
    session.mkdir()
    fixture_credentials(session)
    reserve = stack.enter_context(Fixture(session / "reserve.sock"))
    serve(stack, reserve)
    state = session / "mint"
    state.mkdir()
    process, mint = start_fixture_mint(state, session, runtime)
    stack.callback(stop_process, process)
    stack.callback(mint.close)

    current, = expect(mint.get("/v1/keys"))["keysets"]
    mint_quote = expect(mint.post("/v1/mint/quote/bolt11", json={"amount":8,"unit":"sat"}))
    reserve.paid.add(bolt11.decode(mint_quote["request"]).payment_hash)
    outputs, factors = new_outputs(current["id"], [8])
    signature, = expect(mint.post("/v1/mint/bolt11", json={
        "quote":mint_quote["quote"], "outputs":encode_outputs(outputs),
    }))["signatures"]
    funding = session / "funding.json"
    funding.write_text(json.dumps([proof(signature, factors[0], current["keys"])]))

    server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), FixtureWallet))
    server.mint = mint
    server.wallet_spend = False
    serve(stack, server)
    subprocess.run(["node", browser, f"http://127.0.0.1:{server.server_port}", funding], timeout=90, check=True)
    assert reserve.pay_attempts == 0
    print("Exact issuer used one synthetic funding quote and made zero outgoing Lightning payment attempts.")
