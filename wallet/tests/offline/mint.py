"""One anonymous pipe, one temporary mint. No HTTP listener or external payment."""
import asyncio
import contextlib
import hashlib
import json
import os
import re
import sys
import tempfile
import traceback
from pathlib import Path

import httpx
from zero_fee_acceptance import (
    FundingFixture, bounded_polling, check_states, close_ledger, fund, isolate, open_ledger, totals,
)


class IssuerSourceMismatch(Exception):
    """A fixed failure category with no paths or imported module data."""


async def principal(ledger, reserve, recipient):
    """Separately fund exactly one new locked sat before the measured window."""
    from invoices import Incoming
    from cashu.core.errors import NotAllowedError
    from cashu.core.models import PostMeltQuoteRequest

    assert re.fullmatch(r"0[23][0-9a-f]{64}", recipient)
    source = Incoming()
    order = dict(id="principal", sats=1, recipient=recipient,
                 hash=hashlib.sha256(b"isolated fresh principal").hexdigest())
    invoice = await source.prepare(ledger, order)
    assert invoice["amount"] == 1000 and reserve.balance == 21
    try:
        await ledger.melt_quote(PostMeltQuoteRequest(unit="sat", request=invoice["invoice"]))
    except NotAllowedError as exc:
        assert "project quotes require an external Lightning payment" in str(exc)
    else:
        raise AssertionError("project invoice guard failed")
    reserve.fund(invoice["payment_hash"])
    proofs = await source.issue(ledger, reserve, order["id"])
    assert proofs == await source.issue(ledger, reserve, order["id"])
    assert reserve.calls["issued"] == 1 and reserve.balance == 22
    assert len(proofs) == 1 and proofs[0]["id"] == ledger.keyset.id and proofs[0]["amount"] == 1
    return proofs


async def verify_split(ledger, legacy, fresh, swaps):
    old = ledger.keysets[legacy[0].id]
    assert old.input_fee_ppk == 100 and ledger.get_fees_for_proofs(legacy) == 1
    await check_states(ledger, legacy, "UNSPENT")
    value, fees = await ledger.crud.get_balance(keyset=old, db=ledger.db)
    assert (value.amount, fees.amount) == (21, 0)
    if not fresh:
        assert old.active and not swaps
        return
    new = ledger.keyset
    assert not old.active and new.id == fresh[0].id and new.active and new.input_fee_ppk == 0
    await check_states(ledger, fresh, "SPENT" if swaps else "UNSPENT")
    value, fees = await ledger.crud.get_balance(keyset=new, db=ledger.db)
    assert (value.amount, fees.amount) == (1, 0)


async def serve(send, split):
    from cashu.core.base import Proof, Unit
    from cashu.mint import router
    from fastapi import FastAPI

    if split:
        # Confirm the actual imported files, independently of PYTHONPATH.
        # In particular the pending-reader change is only in Goats #223.
        import zero_fee_acceptance
        from cashu.lightning import goats_reserve
        from cashu.mint import ledger as ledger_module
        from cashu.mint.db import write

        for module, expected in (
            (write, "a72db7ecfe72dac472fc090ff9f534c1e0acba1ae4d42a80e1462bf926651a09"),
            (ledger_module, "ab91cc9cb4af2d990b6f6cd5e5bfe5f3e32d6ab731ecf7d5d03cb4c7e757c091"),
            (goats_reserve, "372d92dfefd477a445d28a4dc97f4c364eaaf86eb0a25587315a0d9ade095f36"),
            (zero_fee_acceptance, "0ae20a3864ec2488fab387da72f752e338d17dea9569bcacb73759fc8b9a95ee"),
        ):
            if hashlib.sha256(Path(module.__file__).read_bytes()).hexdigest() != expected:
                raise IssuerSourceMismatch

    reserve = FundingFixture()
    ledger = await open_ledger(reserve)
    router.ledger = ledger
    app = FastAPI()
    app.include_router(router.router)
    swaps = restores = 0
    requested = iter([21] if split else [1, 21, 100])
    legacy, fresh = [], []
    try:
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app),
                                     base_url="https://mint.invalid", trust_env=False) as api:
            for line in sys.stdin.buffer:
                request = json.loads(line)
                if request["op"] == "fund":
                    n = next(requested)
                    assert n == request["sats"]
                    proofs = await fund(ledger, reserve, n)
                    if split:
                        assert sorted(p.amount for p in proofs) == [1, 4, 16]
                        legacy = proofs
                    send([dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C) for p in proofs])
                elif request["op"] == "principal":
                    assert split and legacy and not fresh and swaps == 0
                    await verify_split(ledger, legacy, fresh, swaps)
                    await ledger.activate_mnemonic_keyset(Unit.sat, input_fee_ppk=0)
                    await close_ledger(ledger)
                    ledger = await open_ledger(reserve)
                    router.ledger = ledger
                    assert ledger.keyset.input_fee_ppk == 0 and not ledger.keysets[legacy[0].id].active
                    locked = await principal(ledger, reserve, request["recipient"])
                    fresh = [Proof(**p) for p in locked]
                    await verify_split(ledger, legacy, fresh, swaps)
                    send(locked)
                elif request["op"] == "snapshot":
                    if split:
                        await verify_split(ledger, legacy, fresh, swaps)
                    outstanding, fees = await totals(ledger)
                    assert outstanding == reserve.balance and fees == 0
                    assert not reserve.calls["unexpected"]
                    send(dict(outstanding=outstanding, fees=fees, backing=reserve.balance,
                              calls=dict(reserve.calls), swaps=swaps, restores=restores))
                elif request["op"] == "rotate":
                    assert not split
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
                    if split and path == "/v1/swap":
                        assert fresh
                        for key in ("inputs", "outputs"):
                            assert [(p["id"], p["amount"]) for p in request["body"][key]] == [(fresh[0].id, 1)]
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
        assert sys.argv[1:] in ([], ["--principal"])
        split = bool(sys.argv[1:])
        isolate(Path(tmp), 100 if split else 0)
        # The private pipe carries disposable wallet material. Never print it to test logs.
        pipe = sys.stdout
        try:
            with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                def send(response):
                    print(json.dumps(response), file=pipe, flush=True)
                asyncio.run(bounded_polling(serve(send, split)))
        except Exception as error:
            frames = traceback.extract_tb(error.__traceback__)
            at = [str(frame.lineno) for frame in frames if frame.filename == __file__]
            raise SystemExit(f"fixture {type(error).__name__} at {','.join(at)}") from None
