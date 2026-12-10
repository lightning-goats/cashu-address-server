from contextlib import ExitStack
from pathlib import Path
import os
import subprocess
import sys
from unittest.mock import patch

from attended_cas import start_cas, wait_for
from attended_mint import fixture, stop_process

root, support, binary, inbox = map(Path, sys.argv[1:])
pg = Path("/usr/lib/postgresql/18/bin")
with ExitStack() as stack:
    adapter, mint = stack.enter_context(fixture(support, binary, 0))
    edge = adapter.root / "edge.sock"
    spawn = subprocess.Popen

    def start_with_fixture_inbox(args, *pos, **kwargs):
        if isinstance(args, list) and args == [binary, "inbox"]:
            args = [inbox]
            kwargs["env"] = {**kwargs["env"], "CAS_FIXTURE_MINT_HTTP": mint["wallet_upstream"]}
        if args == [binary, "serve"] and os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes":
            kwargs["env"] = {**kwargs["env"], "CAS_WALLET_API_ORIGIN": "https://wallet.fixture.test"}
        return spawn(args, *pos, **kwargs)

    with patch("subprocess.Popen", side_effect=start_with_fixture_inbox):
        processes = start_cas(stack, binary, pg, adapter, mint,
                             edge, "https://addresses.example.com", "https://mint.example.com",
                             "wss://relay.example.com", None, True)
    child = subprocess.Popen(["node", Path(__file__).with_name("browser.cjs"), root, edge, mint["wallet_upstream"]])
    stack.callback(stop_process, child)
    processes["browser"] = child
    wait_for((root / "invoice-ready").is_file, processes, "one browser LNURL invoice", 40)
    def snapshot():
        return subprocess.check_output([
            pg / "psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-h", adapter.root,
            "-U", "fixture", "-d", "cashu_address", "-c",
            "SELECT count(*) || ':' || count(p.paid_at) || ':' || count(i.operation) "
            "FROM personal_payment p LEFT JOIN personal_issuance i USING (operation)"
        ], text=True).strip()

    assert snapshot() == "1:0:0"
    assert len(adapter.pending() if hasattr(adapter, "pending") else
               {quote["payment_hash"] for _, quote in adapter.quotes.values()} - adapter.settled_at.keys()) == 1
    adapter.settlement_requests.put_nowait(1)
    wait_for(lambda: snapshot() == "1:1:1", processes, "one CAS-issued paid invoice", 45)
    (root / "issuance-ready").touch(exist_ok=False)
    assert child.wait(timeout=50) == 0
    assert snapshot() == "1:1:1"
    assert adapter.reserve.pay_attempts == 0
    print("Database before settlement 1:0:0. After browser import and replay 1:1:1. No real Lightning spend.")
