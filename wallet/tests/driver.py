from contextlib import ExitStack
from pathlib import Path
import os
import json
from hashlib import sha256
import sqlite3
import subprocess
import sys
from unittest.mock import patch

from attended_cas import start_cas, wait_for
from attended_mint import fixture, stop_process
from mint_acceptance import invoice

root, support, binary, inbox = map(Path, sys.argv[1:])
pg = Path("/usr/lib/postgresql/18/bin")
melt_fault = os.environ.get("CAS_WALLET_TEST_MELT_FAULT")
expiry_test = os.environ.get("CAS_WALLET_TEST_EXPIRY") == "yes"
direct = os.environ.get("CAS_WALLET_TEST_DIRECT") == "yes"
real_direct = os.environ.get("CAS_WALLET_TEST_DIRECT_REAL") == "yes"
assert not real_direct or (direct and os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes")
cas_origin = "https://lightning-goats.com" if real_direct else "https://addresses.example.com"
wallet_origin = "https://wallet.lightning-goats.com" if real_direct else "https://wallet.fixture.test"
runtime = Path(os.environ["CAS_WALLET_TEST_ISSUER_RUNTIME"]) if melt_fault or direct else None
with ExitStack() as stack:
    if expiry_test:
        assert melt_fault == "before" and runtime
        stack.enter_context(patch.dict(os.environ, {"MELT_QUOTE_TTL": "15"}))
    adapter, mint = stack.enter_context(fixture(support, binary, 0, issuer_runtime=runtime, wallet_spend=bool(melt_fault)))
    if melt_fault:
        metadata = json.dumps([["text/plain","Disposable browser recipient"]], separators=(",",":"))
        digest = sha256(metadata.encode()).hexdigest()
        adapter.reserve.destination = invoice(8, digest=digest)
        (root / "spend-invoice").write_text(adapter.reserve.destination[0])
        (root / "address-fixture.json").write_text(json.dumps({
            "metadata": metadata,
            "invoice": adapter.reserve.destination[0],
            "wrong_amount": invoice(9, digest=digest)[0],
            "wrong_metadata": invoice(8, digest="cd" * 32)[0],
        }))
    edge = adapter.root / "edge.sock"
    spawn = subprocess.Popen
    edge_env = {}

    def start_with_fixture_inbox(args, *pos, **kwargs):
        if isinstance(args, list) and args == [binary, "inbox"]:
            args = [inbox]
            kwargs["env"] = {**kwargs["env"], "CAS_FIXTURE_MINT_HTTP": mint["wallet_upstream"]}
        if args == [binary, "serve"]:
            if os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes":
                kwargs["env"] = {**kwargs["env"], "CAS_WALLET_API_ORIGIN": wallet_origin}
            if real_direct:
                edge_env.update(kwargs["env"])
        return spawn(args, *pos, **kwargs)

    with patch("subprocess.Popen", side_effect=start_with_fixture_inbox):
        processes = start_cas(stack, binary, pg, adapter, mint,
                             edge, cas_origin, "https://mint.example.com",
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
    if melt_fault and not expiry_test:
        wait_for((root / "settle-melt").is_file, processes, "browser observed a durable pending melt", 90)
        assert adapter.reserve.pay_attempts == 1
        adapter.reserve.complete_sends = True
        (root / "melt-ready").touch(exist_ok=False)
    if real_direct:
        wait_for((root / "fixed-direct-requested").is_file, processes, "sender funded before fixed-alias verification", 90)
        fixed_edge = root / "fixed-direct.sock"
        log = stack.enter_context((root / "fixed-direct.log").open("ab"))
        server = spawn([binary, "serve"], env={**edge_env, "CAS_DIRECT_CASHU_ENABLED": "yes",
            "CAS_FIXED_FREE_OWNER": os.environ["CAS_WALLET_TEST_RECIPIENT"],
            "CAS_FIXED_FREE_ALIAS": "recipient",
            "CAS_EDGE_ENDPOINT": str(fixed_edge)}, stdout=log, stderr=log)
        stack.callback(stop_process, server)
        processes["fixed-direct"] = server
        wait_for(fixed_edge.is_socket, processes, "fixed-alias CAS socket", 20)
        (root / "fixed-direct-ready").touch(exist_ok=False)
    assert child.wait(timeout=60) == 0
    assert snapshot() == "1:1:1"
    assert adapter.reserve.pay_attempts == (1 if melt_fault and not expiry_test else 0)
    if melt_fault and not expiry_test:
        database = adapter.root / "mint/db/mint.sqlite3"
        with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as db:
            db.execute("PRAGMA query_only=ON")
            quote, = db.execute("SELECT quote, amount, fee_paid FROM melt_quotes WHERE state='PAID'").fetchall()
            assert quote[1:] == (8, 1)
            assert db.execute("SELECT sum(amount) FROM proofs_used WHERE melt_quote=?", (quote[0],)).fetchone() == (14,)
            assert db.execute("SELECT count(*) FROM proofs_pending WHERE melt_quote=?", (quote[0],)).fetchone() == (0,)
            assert db.execute("SELECT sum(amount) FROM promises WHERE melt_quote=? AND c_ IS NOT NULL", (quote[0],)).fetchone() == (4,)
        print("Issuer spent 14 sats of original wallet inputs, debited 8 plus 1 Lightning fee, and signed 4 sats change.")
    if expiry_test:
        with sqlite3.connect((adapter.root / "mint/db/mint.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
            assert db.execute("SELECT state, count(*) FROM melt_quotes GROUP BY state").fetchall() == [("UNPAID", 1)]
            assert db.execute("SELECT count(*) FROM proofs_pending").fetchone() == (0,)
        print("Exact issuer retained one unpaid quote with zero pending proofs and zero reserve payment attempts.")
    print("CAS fixture state 1:0:0 -> 1:1:1. Synthetic outgoing payments:", adapter.reserve.pay_attempts)
