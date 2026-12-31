"""Hypothetical inbound decision for one disconnected NWC test, no server.

The wallet sees simulated invoice and melt interfaces. The SQLite Cashu
issuer still refuses internal project melts. Only the test provider can
retire a synthetic invoice, assign its original blinded outputs and release
its matching proof. No external payment or Direct delivery exists here.
"""
import asyncio
import contextlib
import json
import os
import re
import sys
import tempfile
import time
import traceback
from pathlib import Path
from uuid import NAMESPACE_URL, uuid4, uuid5

import bolt11
import httpx
from invoices import Incoming, Payments
from simulated_inbound import Inbound, digest, transaction
from zero_fee_acceptance import (
    bounded_polling, check_states, close_ledger, fund, isolate, open_ledger, totals, unblind,
)


class ExclusiveFixture(Payments):
    def __init__(self):
        super().__init__()
        self.fence = Inbound(Path.cwd() / "fictional-authority")
        self.incoming = Incoming()
        self.invoices_by_hash = {}
        self.melts = {}
        self.changes = 0
        self.claims = 0
        self.restored = 0

    def fund(self, key):
        # External funding is possible only during the initial setup.
        assert key not in self.invoices_by_hash
        super().fund(key)

    async def prepare(self, ledger, creation):
        from cashu.core.errors import NotAllowedError
        from cashu.core.models import PostMeltQuoteRequest

        op = creation["id"]
        view = await self.incoming.prepare(ledger, creation)
        key = view["payment_hash"]
        if key in self.invoices_by_hash:
            assert self.invoices_by_hash[key] == op
            return view
        bill = self.incoming.bills[op]
        invoice = view["invoice"]
        parsed = bolt11.decode(invoice)
        assert self.inbound[invoice][0] == key and parsed.payment_hash == key
        assert parsed.currency == "bc" and parsed.expiry_time == view["expires_at"]
        assert parsed.amount_msat == creation["sats"] * 1000 == view["amount"]
        assert parsed.description_hash == creation["hash"]
        assert creation["sats"] in (1, 21, 100)
        try:
            await ledger.melt_quote(PostMeltQuoteRequest(unit="sat", request=invoice))
        except NotAllowedError as exc:
            assert "project quotes require an external Lightning payment" in str(exc)
        else:
            raise AssertionError("stock guard missing")
        # Bind the oracle only to invoices created by this temporary test.
        reference = str(uuid5(NAMESPACE_URL, "lightning-goats/mint/receive/" + bill["quote"]))
        with transaction(self.fence.path) as db:
            db.execute("INSERT INTO invoices VALUES(?,?,?,?,?,NULL,NULL)",
                       (key, reference, creation["sats"], bytes.fromhex(self.inbound[invoice][1]), invoice))
        self.invoices_by_hash[key] = op
        return view

    def review(self, payload):
        assert payload["unit"] == "sat"
        invoice = payload["request"]
        key = bolt11.decode(invoice).payment_hash
        op = self.invoices_by_hash[key]
        view = self.incoming.bills[op]["public"]
        assert invoice == view["invoice"] and time.time() < view["expires_at"]
        assert self.fence.lookup(key)["decision"] is None
        assert all(row["request"] != invoice for row in self.melts.values())
        quote = str(uuid4())
        answer = dict(quote=quote, unit="sat", request=invoice, state="UNPAID",
                      amount=view["amount"] // 1000, fee_reserve=0, expiry=view["expires_at"])
        self.melts[quote] = answer
        return answer

    async def submit(self, ledger, payload):
        from cashu.core.base import Proof
        quote = payload["quote"]
        answer = self.melts[quote]
        key = bolt11.decode(answer["request"]).payment_hash
        op = self.invoices_by_hash[key]
        bill = self.incoming.bills[op]
        assert answer["state"] == "UNPAID" and time.time() < answer["expiry"]
        inputs = [Proof(**raw) for raw in payload["inputs"]]
        assert sum(p.amount for p in inputs) == answer["amount"] and not payload.get("outputs")
        assert ledger.get_fees_for_proofs(inputs) == ledger.keyset.input_fee_ppk == 0
        await check_states(ledger, inputs, "UNSPENT")
        outputs = bill["outputs"]
        assert not (await ledger.restore(outputs))[0]
        assert all(json.loads(s)[1]["data"] == bill["terms"]["recipient"] for s, _ in bill["material"])
        # Simulated provider decision and real original-plan Cashu commitment.
        # If any check fails, stop. No fabricated payment based on a swap alone.
        answer["state"] = "PENDING"
        assert self.fence.exclude(key, op) == "excluded"
        assert not self.fence.fund(key)
        await ledger.swap(proofs=inputs, outputs=outputs)
        await check_states(ledger, inputs, "SPENT")
        minted, _ = await self.recover(ledger, bill)
        await check_states(ledger, minted, "UNSPENT")
        assert sum(p.amount for p in minted) == answer["amount"]
        assert self.fence.lookup(key)["operation"] == op
        assert (await ledger.get_mint_quote(bill["quote"])).unpaid
        proof = self.fence.proof_after_commit(key, op)
        assert digest(proof) == key
        self.changes += 1
        self.accepted_at[op] = int(time.time())
        answer.update(state="PAID", payment_preimage=proof.hex(), change=[])
        return answer

    async def recover(self, ledger, bill):
        outputs, signatures = await ledger.restore(bill["outputs"])
        assert bill["outputs"] == outputs
        proofs = unblind(ledger, outputs, bill["material"], signatures)
        assert ledger.get_fees_for_proofs(proofs) == 0
        return proofs, signatures

    async def receipt(self, ledger, op, evidence):
        bill = self.incoming.bills[op]
        view = bill["public"]
        key = view["payment_hash"]
        assert self.fence.lookup(key)["operation"] == op and op in self.accepted_at
        assert (await ledger.get_mint_quote(bill["quote"])).unpaid
        if evidence:
            proof = self.fence.proof_after_commit(key, op)
            return dict(payment_hash=key, amount=view["amount"], paid_at=self.accepted_at[op],
                        preimage=proof.hex())
        proofs, signatures = await self.recover(ledger, bill)
        self.restored += 1
        return [dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C, dleq=dict(
            e=sig.dleq.e, s=sig.dleq.s, r=factor.secret.hex()))
                for p, sig, (_, factor) in zip(proofs, signatures, bill["material"], strict=True)]

    async def request(self, ledger, client, message):
        method, path = message["method"], message["path"]
        body = message.get("body")
        if (method, path) == ("POST", "/v1/melt/quote/bolt11"):
            return self.review(body)
        if (method, path) == ("POST", "/v1/melt/bolt11"):
            return await self.submit(ledger, body)
        if method == "GET" and re.fullmatch(r"/v1/melt/quote/bolt11/[a-f0-9-]{36}", path):
            return self.melts[path.rsplit("/", 1)[1]]
        assert (method == "GET" and re.fullmatch(r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66})", path)
                or method == "POST" and path in {"/v1/checkstate", "/v1/swap", "/v1/restore"})
        response = await client.request(method, path, json=body)
        assert response.status_code == 200
        self.claims += path == "/v1/swap"
        return response.json()


async def serve(send):
    from cashu.mint import router
    from fastapi import FastAPI

    fabric = ExclusiveFixture()
    ledger = await open_ledger(fabric)
    router.ledger = ledger
    app = FastAPI()
    app.include_router(router.router)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app),
                                 base_url="https://mint.invalid", trust_env=False) as client:
        for line in sys.stdin.buffer:
            request = json.loads(line)
            kind = request["op"]
            if kind == "fund":
                assert fabric.balance == 0
                coins = []
                for value in (1, 21, 100):
                    coins.extend(await fund(ledger, fabric, value))
                send([dict(id=p.id, amount=p.amount, secret=p.secret, C=p.C) for p in coins])
            elif kind == "test_node":
                send(dict(pubkey=fabric.signer.public_key.format().hex(),
                          block_height=0, block_hash=digest(b"offline block")))
            elif kind == "make":
                send(await fabric.prepare(ledger, request))
            elif kind in ("issue", "test_evidence"):
                send(await fabric.receipt(ledger, request["id"], kind == "test_evidence"))
            elif kind == "reopen":
                await close_ledger(ledger)
                ledger = await open_ledger(fabric)
                router.ledger = ledger
                send(True)
            elif kind == "snapshot":
                outstanding, fees = await totals(ledger)
                assert outstanding == fabric.balance == 122 and fees == 0
                assert fabric.fence.backing() == (0, 0)
                assert not fabric.outgoing and not fabric.calls["dispatch"] and not fabric.calls["unexpected"]
                send(dict(backing=fabric.balance, fees=fees, transitions=fabric.changes,
                          claims=fabric.claims, restores=fabric.restored, requests=fabric.fence.counters(),
                          dispatch=fabric.calls["dispatch"], invoices=len(fabric.invoices_by_hash)))
            elif kind == "http":
                send(await fabric.request(ledger, client, request))
            else:
                raise AssertionError("unsupported test command")
    await close_ledger(ledger)


if __name__ == "__main__":
    if not __debug__ or sys.argv[1:] or sys.stdin.isatty() or sys.stdout.isatty():
        raise SystemExit("test driver required")
    with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp), open(os.devnull, "w") as sink:
        isolate(Path(tmp), 0)
        os.environ["LG_RESERVE_NETWORK"] = "mainnet"  # fixture wire prefix only
        pipe = sys.stdout
        try:
            with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                def send(response):
                    print(json.dumps(response), file=pipe, flush=True)
                asyncio.run(bounded_polling(serve(send)))
        except Exception as error:
            frames = traceback.extract_tb(error.__traceback__, limit=100)
            at = [str(frame.lineno) for frame in frames if frame.filename == __file__]
            raise SystemExit(f"fixture {type(error).__name__} at {','.join(at)}") from None
