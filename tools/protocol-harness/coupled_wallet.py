"""Test-only bridge to the single recovered issuer over an inherited socket.

The browser fixture runs in another process with disposable CAS enrollment.
The issuer, spent history and funding are the ones recovered from the guest
trial. There is no fund/issue call to the mint and no production listener.
"""
from contextlib import ExitStack
import json
import os
import re
import socket
import subprocess
import sys

from mint_acceptance import wallet_state
import proof_history


def browser_trial(binary, pg, db, coin, history, check, cold, open_issuer):
    swaps = restores = reopens = grants = 0
    inputs = []
    with ExitStack() as stack:
        mint = stack.enter_context(open_issuer(db))
        assert wallet_state(mint, coin) == "UNSPENT"

        def rpc(request):
            nonlocal swaps, restores, reopens, grants, db, mint
            op = request["op"]
            if op == "fund":
                assert not grants and not swaps and request["sats"] == coin["amount"] == 1
                grants += 1
                return [{k: coin[k] for k in ("id", "amount", "secret", "C")}]
            assert grants == 1
            if op == "snapshot":
                check(db, swaps)
                return dict(outstanding=45, backing=45, fees=0, swaps=swaps, restores=restores)
            if op == "reopen":
                assert (swaps, restores, reopens) in ((3, 0, 0), (4, 1, 1))
                stack.close()
                db = cold(db, swaps)
                mint = stack.enter_context(open_issuer(db))
                reopens += 1
                assert all(wallet_state(mint, item) == "SPENT" for item in inputs)
                check(db, swaps)
                return True
            assert op == "http"
            path, method, body = request["path"], request["method"], request.get("body")
            assert (method == "GET" and re.fullmatch(r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66})", path)
                    or method == "POST" and path in {"/v1/checkstate", "/v1/swap", "/v1/restore"})
            if path == "/v1/swap":
                assert swaps < 4 and (swaps < 3 or reopens == restores == 1)
                item, = body["inputs"]
                output, = body["outputs"]
                assert item["amount"] == output["amount"] == 1
                if not inputs:
                    assert proof_history.spent(coin) == proof_history.spent(item)
                assert wallet_state(mint, item) == "UNSPENT"
            if path == "/v1/restore":
                assert (swaps, restores, reopens) == (3, 0, 1)
            response = mint.request(method, path, json=body)
            assert response.status_code == 200
            result = response.json()
            if path == "/v1/swap":
                proof_history.observe(history, body, result)
                inputs.append(item)
                swaps += 1
                assert wallet_state(mint, item) == "SPENT"
            if path == "/v1/restore":
                out, = result["outputs"]
                sig, = result["signatures"]
                assert proof_history.promise(None, 0, out["id"], out["amount"], out["B_"],
                                             sig["C_"]) == history["promises"][-1]
                restores += 1
            return result

        run_driver(binary, pg, rpc)
    assert (grants, swaps, restores, reopens) == (1, 4, 1, 2)
    check(db, swaps)
    print("PASS one recovered guest sat, four distinct spent inputs, one original return output, "
          "two cold restarts, 45 fixture backing, 45 outstanding, zero fees")


def run_driver(binary, pg, rpc):
    parent, child = socket.socketpair()
    with parent, child:
        parent.settimeout(100)
        command = ["bash", "wallet/tests/offline/mcp-browser.sh", sys.executable, pg, binary]
        env = dict(os.environ, CAS_TEST_COUPLED_FD=str(child.fileno()))
        with subprocess.Popen(command, cwd=env["CAS_TEST_WALLET_ROOT"], env=env,
                              stdin=subprocess.DEVNULL, pass_fds=(child.fileno(),)) as process:
            child.close()
            try:
                with parent.makefile("rb") as stream:
                    for line in stream:
                        reply = rpc(json.loads(line))
                        parent.sendall(json.dumps(reply).encode()+b"\n")
            finally:
                parent.close()
                try:
                    status = process.wait(timeout=35)
                except subprocess.TimeoutExpired:
                    process.kill()
                    raise
            assert status == 0
