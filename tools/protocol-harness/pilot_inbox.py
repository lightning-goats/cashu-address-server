"""Isolated, zero-rate positive inbox test with the two signed review binaries."""
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory
import time

import packaged_guest as guest
import paired_guest as paired
import proof_history
from coupled_wallet import run_driver
from full_value import Transfers
from mint_acceptance import wallet_state

ORIGIN = "https://lightning-goats.com"
ISSUER = "https://mint.lightning-goats.com"
AUTOMATIC = int(os.environ["CAS_TEST_INBOX_RECEIPTS"])
BOTH = os.environ["CAS_TEST_INBOX_BOTH"] == "yes"
assert AUTOMATIC in (1, 8, 54) and (not BOTH or AUTOMATIC == 1)
DELIVERY = AUTOMATIC == 8
INTERRUPTED = os.environ.get("CAS_TEST_INTERRUPT_RETURN") == "yes"
assert not INTERRUPTED or AUTOMATIC == 1
RECEIPTS = AUTOMATIC + 2  # Guest ordinary and incumbent zap
SWAPS = AUTOMATIC + 4 + 1  # Two Direct legs, then the guest claim
FIXED_SATS = 15 * AUTOMATIC


def sign(owner, event):
    # Disposable NIP-07 fixture. Only the ordinary inbox challenges on
    # the test origin. Never accept a host or signer from a real profile.
    assert event["kind"] == 27235 and event["content"] == ""
    assert abs(event["created_at"] - time.time()) < 30
    url, method, payload = event["tags"]
    assert url[0] == "u" and method == ["method", "POST"]
    assert re.fullmatch(r"https://lightning-goats\.com/api/v1/inbox(?:/automatic/session|/export)?"
                        r"\?challenge=[A-Za-z0-9_-]{43}", url[1])
    assert payload[0] == "payload" and re.fullmatch(r"[0-9a-f]{64}", payload[1])
    fields = [0, guest.pub(owner), event["created_at"], 27235, event["tags"], ""]
    digest = hashlib.sha256(json.dumps(fields, separators=(",", ":")).encode()).digest()
    return {**event, "id": digest.hex(), "pubkey": guest.pub(owner), "sig": owner.sign_schnorr(digest).hex()}


def fund(trial, base, services, requests):
    assert len(requests) == 2 and requests[0] != requests[1]
    for i, (owner, name) in enumerate([(trial.owner, "first"), (trial.guest, "second")]):
        with guest.connect(trial.root, base, 2+i) as client:
            result = guest.signed_post(client, owner, "/api/v1/account/challenge", {
                "wallet_request": requests[i], "expected_version": 0,
                "expected_address": name+"@lightning-goats.com", "disclose_direct_request": False,
            })
            assert result["address"] == name+"@lightning-goats.com" and result["route_version"] == 1
            guest.signed_post(client, owner, "/api/v1/account/direct-cashu/challenge",
                              {"alias": name, "route_version": 1, "enabled": True}, no_content=True)
    assert guest.sql(trial.db, "SELECT count(*) FROM direct_cashu_route") == "2"
    with guest.connect(trial.root, base, 5) as payer:
        hashes = {guest.invoice(payer, "first", origin=ORIGIN),
                  guest.invoice(payer, "first", guest.zap(trial.owner, trial.signer), origin=ORIGIN)}
        if not BOTH:
            hashes.add(guest.invoice(payer, "second", origin=ORIGIN))
    initial = 2 if BOTH else 3
    assert len(hashes) == initial
    trial.adapter.settlement_requests.put_nowait(initial)
    guest.wait_for(lambda: trial.issued(initial), services, "original test receipts")
    if AUTOMATIC > 1:
        # Build the backlog on the disposable edge socket. These are real
        # claimant and issuer writes, separate from the timed HTTPS reads.
        # Use the same signed owner and historical route for all of them.
        guest.step("populate signed inbox backlog")
        with guest.unix_client(trial.root / "edge.sock") as seed:
            for _ in range(AUTOMATIC - 1):
                hashes.add(guest.invoice(seed, "first", origin=ORIGIN))
        assert len(hashes) == RECEIPTS
        trial.adapter.settlement_requests.put_nowait(AUTOMATIC - 1)
        guest.wait_for(lambda: trial.issued(RECEIPTS), services, "backlog issuance", timeout=120)
    trial.pause.touch()
    ids = guest.sql(trial.db, "SELECT operation FROM personal_payment ORDER BY "
                    "zap_event IS NOT NULL, guest_since IS NOT NULL, created_at DESC, operation DESC").splitlines()
    assert len(ids) == RECEIPTS - int(BOTH) and set(ids) == set(trial.adapter.issued)
    eligible = guest.sql(trial.db, "SELECT operation FROM owner_payment_inbox "
                         "WHERE automatic_admitted_at IS NOT NULL ORDER BY created_at DESC, operation DESC")
    assert eligible.splitlines() == ids[:AUTOMATIC]
    with guest.connect(trial.root, base, 6) as first, guest.connect(trial.root, base, 7) as second:
        original = [guest.export(first, trial.owner, ids[0], issuer=ISSUER)]
        if AUTOMATIC > 1:
            with guest.unix_client(trial.root / "edge.sock") as seed:
                original.extend(guest.export(seed, trial.owner, op, issuer=ISSUER) for op in ids[1:AUTOMATIC])
        if not BOTH:
            original.append(guest.export(second, trial.guest, ids[-2], issuer=ISSUER))
        original.append(guest.export(first, trial.owner, ids[-1], issuer=ISSUER))
    assert all(wallet_state(trial.adapter.mint, item) == "UNSPENT" for batch in original for item in batch)
    return original


def fund_guest(trial, base, services):
    # Separate funding after the Direct and revocation checkpoints. The
    # guest could only use the received 1 sat during the round trip.
    guest.step("new ordinary guest receipt after revocation")
    assert trial.issued(2)
    with guest.connect(trial.root, base, 9) as payer:
        trial.pause.unlink()
        try:
            guest.invoice(payer, "second", origin=ORIGIN)
        finally:
            trial.pause.touch()
        trial.adapter.settlement_requests.put_nowait(1)
        guest.wait_for(lambda: trial.issued(3), services, "new guest receipt")
        operation = guest.sql(trial.db, "SELECT operation FROM guest_automatic_inbox")
        assert operation in trial.adapter.issued
        return guest.export(payer, trial.guest, operation, issuer=ISSUER)


def exercise(trial, base, db, history, stack, status, *, binding=None):
    assert not INTERRUPTED or binding
    direct_swaps = 3 if INTERRUPTED else 4
    services = stack.enter_context(trial.services())
    owners = (trial.owner, trial.guest)
    batches = []
    pending = []
    committed = {}
    swaps = restores = 0
    rolled_back = False
    direct_checked = False
    delivery = None
    mint = trial.adapter.mint

    def rpc(request):
        nonlocal swaps, restores, rolled_back, direct_checked, delivery
        op = request["op"]
        if op == "start":
            return {"owners": [guest.pub(owner) for owner in owners], "signer": guest.pub(trial.signer),
                    "phase": "capture" if binding else "pilot"}
        if op == "admit":
            assert not batches
            guest.step("native enrollment and funding")
            enroll = binding.fund if binding else fund
            batches.extend(enroll(trial, base, services, request["routes"]))
            # Defer the four newest entries until after the second page.
            # Match every swap to the exact expected original set in order.
            status.pending_sets = 4 if AUTOMATIC == 54 else 0
            fixed = batches[:AUTOMATIC]
            pending.extend(fixed[status.pending_sets:] + fixed[:status.pending_sets])
            guest.step("inbox browsers")
            return True
        assert batches
        if op == "delivery-start":
            assert DELIVERY and not binding and direct_checked and not delivery and swaps == AUTOMATIC + 4
            delivery = Transfers(trial, db, history, batches)
            return True
        if op == "delivery-check":
            return delivery.confirm(request["step"])
        if op == "fund-guest":
            assert not binding and BOTH and direct_checked and swaps == AUTOMATIC + 4 and len(batches) == 2
            batches.insert(1, fund_guest(trial, base, services))
            return True
        if op == "checkpoint":
            assert binding and direct_checked and swaps == AUTOMATIC + direct_swaps and not restores and not rolled_back
            binding.freeze(trial, base, services, request)
            return True
        if op == "sign":
            assert request["index"] in (0, 1)
            return sign(owners[request["index"]], request["event"])
        if op == "check":
            assert swaps == request["count"]
            # Check both ledgers before Direct, after each leg, at the
            # lost reply and after recovery. Amounts count inputs consumed.
            assert not pending and status.pending_sets == 0
            consumed = FIXED_SATS + {0: 0, 2: 2, 3: 3, 4: 4, 5: 19}[swaps - AUTOMATIC]
            initial = BOTH and swaps < SWAPS
            assert len(batches) == RECEIPTS - int(initial)
            paired.reconcile(db, *paired.save_state(trial.adapter), history, spent=consumed, receipts=len(batches))
            if swaps == AUTOMATIC + direct_swaps:
                direct_checked = True
            for i, batch in enumerate(batches):
                expected = "SPENT" if i < AUTOMATIC or (i == AUTOMATIC and swaps == SWAPS) else "UNSPENT"
                assert all(wallet_state(mint, item) == expected for item in batch)
            return True
        if op == "rollback":
            assert swaps == SWAPS and not rolled_back and trial.pause.exists()
            guest.step("restricted web and no-agent wallet rollback")
            stack.close()
            trial.policy["CAS_DIRECT_CASHU_ENABLED"] = "no"
            if BOTH:
                del trial.policy["CAS_GUEST_AUTOMATIC_SINCE_UNIX"]
                trial.binary = trial.fallback
            stack.enter_context(trial.services(fallback=True))
            assert guest.sql(trial.db, "SELECT count(*) FROM direct_cashu_consent") == "2"
            assert guest.sql(trial.db, "SELECT count(*) FROM address WHERE kind='free'") == "2"
            with guest.connect(trial.root, base, 8) as client:
                assert client.get("/api/v1/direct-cashu/second").status_code == 404
                assert not client.post("/api/v1/account/challenge").is_success
                assert not client.get("/.well-known/lnurlp/second").is_success
            rolled_back = True
            return True
        assert op == "http"
        method, path, body = request["method"], request["path"], request.get("body")
        assert (method == "GET" and re.fullmatch(r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66})", path)
                or method == "POST" and path in {"/v1/checkstate", "/v1/swap", "/v1/restore"})
        if delivery and path in {"/v1/swap", "/v1/restore"}:
            return delivery.exchange(request["wallet"], path, body)
        if path == "/v1/swap":
            assert swaps < SWAPS
            if swaps < AUTOMATIC or swaps == SWAPS - 1:
                # The ordinary automatic and manual receipts must be the
                # exact originals. No zap or other equal-value substitute.
                original = pending.pop(0) if swaps < AUTOMATIC else batches[-2]
                assert sorted(map(proof_history.spent, body["inputs"])) == sorted(map(proof_history.spent, original))
                assert sum(out["amount"] for out in body["outputs"]) == 15
            else:
                assert [item["amount"] for item in body["inputs"]] == [1]
                assert [item["amount"] for item in body["outputs"]] == [1]
                if INTERRUPTED:
                    # Original Send, guest collection, guest return commitment.
                    assert request["wallet"] == (0, 1, 1)[swaps - AUTOMATIC]
            swaps += 1
        if path == "/v1/restore":
            assert rolled_back and restores == 0
        answer = mint.request(method, path, json=body)
        assert answer.is_success
        result = answer.json()
        if INTERRUPTED and path == "/v1/swap" and swaps == AUTOMATIC + direct_swaps:
            binding.observe_return(body, history["promises"][-1])
        if path == "/v1/swap" and swaps == SWAPS:
            # The SDK can sort the wire outputs when it submits a swap.
            # Bind each restore to its index at issuance, not its position
            # in the independently ordered recovery request.
            outputs = body["outputs"]
            assert outputs and not committed
            witness = history["promises"][-len(outputs):]
            for index, (output, entry) in enumerate(zip(outputs, witness, strict=True)):
                assert output["B_"] not in committed
                committed[output["B_"]] = (index, entry)
        if path == "/v1/restore":
            assert committed and len(body["outputs"]) == len(committed)
            positions = []
            for wanted, out, sig in zip(body["outputs"], result["outputs"], result["signatures"], strict=True):
                # Nutshell may serialize the optional C_ on an unsigned
                # blinded message as null. Only signatures carry C_.
                assert wanted.get("C_") is None and out.get("C_") is None
                assert all(out[k] == wanted[k] for k in ("id", "amount", "B_"))
                index, entry = committed.pop(out["B_"])
                positions.append(index)
                assert (out["id"], out["amount"]) == (sig["id"], sig["amount"])
                assert proof_history.promise(None, index, out["id"], out["amount"], out["B_"], sig["C_"]) == entry
            assert not committed
            print("PASS restored all", len(positions), "original promises by identity and mint index,"
                  " reordered request:", positions != sorted(positions))
            restores += 1
        return result

    run_driver(["node", "wallet/agent/pilot-inbox.mjs", base, trial.root / "server.crt"], rpc)
    expected = (AUTOMATIC+direct_swaps, 0, False) if binding or DELIVERY else (SWAPS, 1, True)
    assert (swaps, restores, rolled_back) == expected and not trial.adapter.errors
    assert guest.sql(trial.db, "SELECT count(*) FROM personal_issuance") == str(RECEIPTS)
    assert guest.sql(trial.db, "SELECT count(*) FROM public_profile") == "0"
    if DELIVERY:
        return delivery.finish()
    return FIXED_SATS+(direct_swaps if binding else 19)


def main():
    if not __debug__ or os.getuid() == 0 or os.environ.get("CAS_TEST_GUEST_RECOVERY") != "1":
        raise RuntimeError("disposable unprivileged fixture required")
    support, binary, fallback = map(Path, sys.argv[1:])
    paired.prepare_mint_support(support)
    with TemporaryDirectory(prefix="inbox-") as directory:
        root = Path(directory)
        with paired.services(root, binary, fallback) as (trial, db, history):
            trial.policy.update(CAS_INBOX_AUTOMATIC_ENABLED="yes", CAS_DELIVERY_NEW_SINCE_UNIX=str(int(time.time())-2),
                                CAS_ORIGIN=ORIGIN, CAS_MINT_URL=ISSUER, CAS_DIRECT_CASHU_ENABLED="yes",
                                CAS_WALLET_API_ORIGIN="https://wallet.lightning-goats.com")
            if BOTH:
                trial.policy["CAS_GUEST_AUTOMATIC_SINCE_UNIX"] = trial.policy["CAS_GUEST_SINCE_UNIX"]
            with guest.disposable_postgres(root, guest.PG, binary.parent), \
                    guest.ingress(root, binary.parent, canonical=True) as base, \
                    guest.local_status(root, trial.adapter.mint, canonical=True) as status:
                guest.step("migrate and grant roles")
                guest.run(binary, "migrate", env=trial.env("migrate"))
                guest.run(guest.PG / "psql", "-Xqw", "-h", root, "-U", "cas_migrate", "-d", guest.DATABASE,
                          "-v", "ON_ERROR_STOP=1", "-f", binary.parent / "deploy/native/roles.sql")
                with ExitStack() as stack:
                    spent = exercise(trial, base, db, history, stack, status)
            registry, funding = paired.save_state(trial.adapter)
        guest.step("verify original redemptions")
        paired.reconcile(db, registry, funding, history, spent=spent, receipts=RECEIPTS)
        if DELIVERY:
            with paired.reopened(root, root / "mint", funding):
                paired.reconcile(db, registry, funding, history, spent=spent, receipts=RECEIPTS)
            print("PASS final issuer restart, 120/0 spendable, 30 unclaimed, 150 backed and owed,"
                  " zero fees and no outbound payment")
            return
        print(f"PASS original receipts, automatic {FIXED_SATS}, guest {'automatic' if BOTH else 'manual'} 15, zap 15 unspent, "
              f"{15*RECEIPTS} backed, {15*RECEIPTS} outstanding, no fee, no outbound payment")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        trace = []
        current = sys.exc_info()[2]
        while current:
            trace.append(Path(current.tb_frame.f_code.co_filename).name+":"+str(current.tb_lineno))
            current = current.tb_next
        print("FAIL", guest.stage, type(error).__name__, " ".join(trace[-6:]), file=sys.stderr)
        sys.exit(1)
