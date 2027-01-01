"""One anonymous pipe, one temporary mint. No HTTP listener or external payment."""
import asyncio
import contextlib
import json
import os
import re
import sys
import tempfile
import traceback
from pathlib import Path

import httpx
from zero_fee_acceptance import (
    FundingFixture, bounded_polling, close_ledger, fund, isolate, open_ledger, totals,
)


async def serve(send):
    from cashu.core.base import Unit
    from cashu.mint import router
    from fastapi import FastAPI

    reserve = FundingFixture()
    ledger = await open_ledger(reserve)
    router.ledger = ledger
    app = FastAPI()
    app.include_router(router.router)
    swaps = restores = 0
    requested = iter([1, 21, 100])
    try:
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app),
                                     base_url="https://mint.invalid", trust_env=False) as api:
            for line in sys.stdin.buffer:
                request = json.loads(line)
                if request["op"] == "fund":
                    n = next(requested)
                    assert n == request["sats"]
                    proofs = await fund(ledger, reserve, n)
                    send([dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C) for p in proofs])
                elif request["op"] == "snapshot":
                    outstanding, fees = await totals(ledger)
                    assert outstanding == reserve.balance and fees == 0
                    assert not reserve.calls["unexpected"]
                    send(dict(outstanding=outstanding, fees=fees, backing=reserve.balance,
                              calls=dict(reserve.calls), swaps=swaps, restores=restores))
                elif request["op"] == "rotate":
                    old = ledger.keyset.id
                    active = await ledger.activate_mnemonic_keyset(Unit.sat, input_fee_ppk=0)
                    assert active.id != old and active.input_fee_ppk == 0
                    send(True)
                elif request["op"] == "reopen":
                    await close_ledger(ledger)
                    ledger = await open_ledger(reserve)
                    router.ledger = ledger
                    send(True)
                elif request["op"] == "http":
                    path = request["path"]
                    method = request["method"]
                    assert (method == "GET" and re.fullmatch(r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66})", path)
                            or method == "POST" and path in {"/v1/checkstate", "/v1/swap", "/v1/restore"})
                    response = await api.request(method, path, json=request.get("body"))
                    assert response.status_code == 200
                    swaps += path == "/v1/swap"
                    restores += path == "/v1/restore"
                    send(response.json())
                else:
                    raise AssertionError("unexpected command")
    finally:
        await close_ledger(ledger)


if __name__ == "__main__":
    if not __debug__ or sys.stdin.isatty() or sys.stdout.isatty():
        raise SystemExit("test driver required")
    with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp), open(os.devnull, "w") as sink:
        isolate(Path(tmp), 0)
        # The private pipe carries disposable wallet material. Never print it to test logs.
        pipe = sys.stdout
        try:
            with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                def send(response):
                    print(json.dumps(response), file=pipe, flush=True)
                asyncio.run(bounded_polling(serve(send)))
        except Exception as error:
            frames = traceback.extract_tb(error.__traceback__)
            at = [str(frame.lineno) for frame in frames if frame.filename == __file__]
            raise SystemExit(f"fixture {type(error).__name__} at {','.join(at)}") from None
