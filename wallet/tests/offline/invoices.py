"""Disposable invoice experiment. No sockets. All reserve outcomes are simulated."""
import asyncio
import contextlib
import hashlib
import json
import os
import re
import secrets
import sys
import tempfile
import time
import traceback
from pathlib import Path
from uuid import uuid4

import bolt11
import httpx
from zero_fee_acceptance import (
    FundingFixture, blind, bounded_polling, close_ledger, fund, isolate, open_ledger, totals, unblind,
)


class Payments(FundingFixture):
    """Only test-created funding and merchant invoices can enter this fixture."""

    def __init__(self):
        super().__init__()
        self.merchant = {}
        self.outgoing = {}
        self.inbound = {}
        self.accepted_at = {}
        self.held = False

    def invoice(self, amount_msat, description_hash=None, expiry=900, age=0):
        secret = secrets.token_bytes(32)
        key = hashlib.sha256(secret).hexdigest()
        tag = bolt11.TagChar
        fields = bolt11.Tags([
            bolt11.Tag(tag.payment_hash, key),
            bolt11.Tag(tag.payment_secret, secrets.token_hex(32)),
            bolt11.Tag(tag.expire_time, expiry),
            bolt11.Tag(tag.description_hash, description_hash) if description_hash else
            bolt11.Tag(tag.description, "disconnected test"),
        ])
        # The reference wallet accepts only the bc wire prefix. This private
        # invoice exists only in the fixture. No node or route backs it.
        invoice = bolt11.Bolt11("bc", int(time.time()) - age, fields,
                                bolt11.MilliSatoshi(amount_msat) if amount_msat else None)
        encoded = bolt11.encode(invoice, private_key=self.signer.to_hex())
        return encoded, key, secret.hex(), invoice.expiry_time

    def order(self, request):
        invoice, key, preimage, _ = self.invoice(request["msat"], request.get("hash"),
                                                 request.get("expiry", 900),request.get("age", 0))
        self.merchant[invoice] = (key, preimage)
        return dict(invoice=invoice, payment_hash=key)

    def result(self, operation):
        row = self.outgoing[operation]
        if self.held or row["preimage"] is None:
            return dict(operation_id=operation, state="pending")
        if row["state"] == "pending":
            self.balance -= row["amount_sat"] + row["fee_sat"]
            assert self.balance >= 0
            self.calls["settled"] += 1
            row["state"] = "settled"
        return dict(row)

    def link(self, invoice):
        # Register a second disconnected issuer's signed invoice as an
        # external destination. Neither side can make its own quote win.
        parsed = bolt11.decode(invoice)
        assert parsed.payment_hash not in self.invoices and invoice not in self.merchant
        self.merchant[invoice] = (parsed.payment_hash, None)
        return True

    def awaiting(self, invoice):
        key, _ = self.merchant[invoice]
        rows = [row for row in self.outgoing.values() if row["payment_hash"] == key]
        return len(rows) == 1 and rows[0]["state"] == "pending"

    def accept(self, invoice):
        # The test fabric calls this only after observing the outbound
        # attempt. The receiver is credited once before releasing the proof.
        key, secret = self.inbound[invoice]
        if key not in self.paid:
            self.fund(key)
            self.calls["inflow"] += 1
            self.accepted_at[invoice] = int(time.time())
        return secret

    def accepted(self, invoice):
        key, _ = self.inbound[invoice]
        if key not in self.paid or invoice not in self.accepted_at:
            return None
        return dict(paid_at=self.accepted_at[invoice], payment_hash=key, amount=self.invoices[key]*1000)

    def finish(self, invoice, secret):
        key, _ = self.merchant[invoice]
        assert hashlib.sha256(bytes.fromhex(secret)).hexdigest() == key
        rows = [row for row in self.outgoing.values() if row["payment_hash"] == key]
        assert len(rows) == 1
        row = rows[0]
        assert row["preimage"] in (None, secret)
        row["preimage"] = secret
        return self.result(row["operation_id"])["state"]

    async def call(self, method, path, payload=None):
        if (method, path) == ("POST", "/v1/invoices"):
            self.calls["created"] += 1
            amount = payload["amount_sat"]
            encoded, key, preimage, expiry = self.invoice(amount * 1000, payload["description"]["description_hash"],
                                                   payload["expiry_secs"])
            self.inbound[encoded] = (key, preimage)
            self.invoices[key] = amount
            return dict(wallet="disposable", network="mainnet", operation_id=payload["operation_id"],
                        invoice=encoded, payment_hash=key, amount_sat=amount, expires_at=expiry)
        if method == "POST" and path in {"/v1/funding/fee", "/v1/funding/payments"}:
            invoice = payload["invoice"]
            key, secret = self.merchant[invoice]
            value = int(bolt11.decode(invoice).amount_msat)
            assert value > 0 and value % 1000 == 0
            if path == "/v1/funding/fee":
                self.calls["estimate"] += 1
                return dict(payment_hash=key, amount_sat=value // 1000, fee_sat=3)
            self.calls["dispatch"] += 1
            operation = payload["operation_id"]
            assert operation not in self.outgoing and payload["max_fee_sat"] == 3
            assert all(existing["payment_hash"] != key for existing in self.outgoing.values())
            self.outgoing[operation] = dict(operation_id=operation, state="pending", amount_sat=value // 1000,
                                            fee_sat=1, payment_hash=key, preimage=secret)
            return self.result(operation)
        if method == "GET" and path.startswith("/v1/funding/payments/"):
            self.calls["lookup"] += 1
            return self.result(path.rsplit("/", 1)[1])
        return await super().call(method, path, payload)


class Incoming:
    """CAS substitute. Persist stable issuance identity across simulated reply loss."""

    def __init__(self):
        self.bills = {}
        self.plans = {}

    def plan(self, ledger, request):
        op = request["id"]
        assert op not in self.bills and op not in self.plans
        plan = blind(ledger, request["sats"], request["recipient"])
        self.plans[op] = (request, plan)
        tuples = [[o.id, o.amount, o.B_] for o in plan[0]]
        return hashlib.sha256(json.dumps(tuples, separators=(",", ":")).encode()).hexdigest()

    async def prepare(self, ledger, request):
        from cashu.core.models import PostMintQuoteRequest
        from cashu.core.nuts import nut20

        op = request["id"]
        if op in self.bills:
            assert self.bills[op]["terms"] == request
            return self.bills[op]["public"]
        private, public = nut20.generate_keypair()
        amount = request["sats"]
        digest = bytes.fromhex(request["hash"])
        quote = await ledger.mint_quote(
            PostMintQuoteRequest(amount=amount, unit="sat", pubkey=public),
            project_id=f"goats-{uuid4()}", description_hash=digest,
        )
        assert quote.unpaid
        if op in self.plans:
            original, (outputs, material) = self.plans[op]
            assert original == {**request, "op": "plan"}
        else:
            outputs, material = blind(ledger, amount, request["recipient"])
        auth = nut20.sign_mint_quote(quote.quote, outputs, private)
        decoded = bolt11.decode(quote.request)
        assert decoded.description_hash == digest.hex()
        view = dict(invoice=quote.request, payment_hash=decoded.payment_hash, expires_at=decoded.expiry_time,
                    created_at=decoded.date, amount=amount * 1000, description_hash=digest.hex())
        self.bills[op] = dict(terms=request, public=view, quote=quote.quote, auth=auth,
                              outputs=outputs, material=material)
        return view

    async def issue(self, ledger, reserve, op):
        bill = self.bills[op]
        key = bill["public"]["payment_hash"]
        if key not in reserve.paid:
            reserve.accept(bill["public"]["invoice"])
        async with asyncio.timeout(4):
            while True:
                status = await ledger.get_mint_quote(bill["quote"])
                if status.paid or status.issued:
                    break
                await asyncio.sleep(0.1)
        outputs = bill["outputs"]
        if status.issued:
            recovered, signatures = await ledger.restore(outputs)
            assert outputs == recovered
        else:
            signatures = await ledger.mint(quote_id=bill["quote"], outputs=outputs, signature=bill["auth"])
            reserve.calls["issued"] += 1
        proofs = unblind(ledger, outputs, bill["material"], signatures)
        return [dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C, dleq=dict(
            e=sig.dleq.e, s=sig.dleq.s, r=factor.secret.hex()))
                for p, sig, (_, factor) in zip(proofs, signatures, bill["material"], strict=True)]


async def serve(send, ppk):
    from cashu.core.base import Method, Unit
    from cashu.mint import router
    from fastapi import FastAPI

    reserve, incoming = Payments(), Incoming()
    ledger = await open_ledger(reserve)
    router.ledger = ledger
    assert ledger.keyset.input_fee_ppk == ppk
    assert ledger.backends[Method.bolt11][Unit.sat].client is None
    app = FastAPI()
    app.include_router(router.router)
    funded = False
    melts = 0
    try:
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app),
                                     base_url="https://mint.invalid", trust_env=False) as api:
            for line in sys.stdin.buffer:
                request = json.loads(line)
                action = request["op"]
                if action == "fund":
                    assert not funded
                    funded = True
                    proofs = await fund(ledger, reserve, 256)
                    send([dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C) for p in proofs])
                elif action == "test_node":
                    # The synthetic issuer is the only node in this fixture.
                    send(dict(pubkey=reserve.signer.public_key.format().hex(),
                              block_height=0, block_hash=hashlib.sha256(b"offline block").hexdigest()))
                elif action == "order":
                    send(reserve.order(request))
                elif action == "link":
                    send(reserve.link(request["invoice"]))
                elif action == "awaiting":
                    send(reserve.awaiting(request["invoice"]))
                elif action == "accepted":
                    send(reserve.accepted(request["invoice"]))
                elif action == "accept":
                    send(reserve.accept(request["invoice"]))
                elif action == "finish":
                    send(reserve.finish(request["invoice"], request["proof"]))
                elif action == "plan":
                    send(incoming.plan(ledger, request))
                elif action == "make":
                    send(await incoming.prepare(ledger, request))
                elif action == "issue":
                    send(await incoming.issue(ledger, reserve, request["id"]))
                elif action == "test_evidence":
                    # Test fabric only. There is no such wallet API on the reserve.
                    bill = incoming.bills[request["id"]]
                    quote = await ledger.get_mint_quote(bill["quote"])
                    paid = reserve.accepted(quote.request)
                    assert quote.issued and paid
                    send(dict(**paid, preimage=reserve.inbound[quote.request][1]))
                elif action == "hold":
                    reserve.held = request["enabled"]
                    send(True)
                elif action == "snapshot":
                    outstanding, fees = await totals(ledger)
                    assert not reserve.calls["unexpected"]
                    send(dict(outstanding=outstanding, fees=fees, backing=reserve.balance,
                              calls=dict(reserve.calls), melts=melts))
                elif action == "reopen":
                    await close_ledger(ledger)
                    ledger = await open_ledger(reserve)
                    router.ledger = ledger
                    send(True)
                elif action == "http":
                    path, method = request["path"], request["method"]
                    assert (method == "GET" and re.fullmatch(
                        r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66}|melt/quote/bolt11/[a-f0-9-]{36})", path
                    ) or method == "POST" and path in {
                        "/v1/checkstate", "/v1/swap", "/v1/restore", "/v1/melt/quote/bolt11", "/v1/melt/bolt11"
                    })
                    if path == "/v1/melt/bolt11":
                        melts += 1
                    response = await api.request(method, path, json=request.get("body"))
                    assert response.status_code == 200
                    send(response.json())
                else:
                    raise AssertionError("unexpected command")
    finally:
        await close_ledger(ledger)


if __name__ == "__main__":
    if not __debug__ or sys.stdin.isatty() or sys.stdout.isatty() or sys.argv[1:] not in ([], ["--old"]):
        raise SystemExit("test driver required")
    with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp), open(os.devnull, "w") as sink:
        rate = 100 if sys.argv[1:] else 0
        isolate(Path(tmp), rate)
        # Require the app's normal wire encoding on the entirely mocked adapter.
        os.environ["LG_RESERVE_NETWORK"] = "mainnet"
        pipe = sys.stdout
        try:
            with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                def send(response):
                    print(json.dumps(response), file=pipe, flush=True)
                asyncio.run(bounded_polling(serve(send, rate)))
        except Exception as error:
            frames = traceback.extract_tb(error.__traceback__)
            at = [str(frame.lineno) for frame in frames if frame.filename == __file__]
            raise SystemExit(f"fixture {type(error).__name__} at {','.join(at)}") from None
