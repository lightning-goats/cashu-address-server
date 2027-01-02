"""Both owner vaults against a pre-invitation PostgreSQL checkpoint.

All secrets are generated for this disconnected trial. Backups, keys, lists,
proofs, signatures and operation identifiers stay inside its private directory.
"""
from contextlib import ExitStack
import hashlib
import json
import re
import time

import guest_fixture
import packaged_guest as guest
import paired_guest as paired
import pilot_inbox as pilot
import proof_history
from coupled_wallet import run_driver
from mint_acceptance import wallet_state

DOMAIN = "lightning-goats.com"
IDENTITIES = ("owner", "guest", "signer")
CAPTURE_SPENT = 18 if pilot.INTERRUPTED else 19


def fingerprint(value):
    return hashlib.sha256(value.encode()).hexdigest()


def policy(trial, *, source, since):
    trial.policy.update(CAS_INBOX_AUTOMATIC_ENABLED="yes", CAS_DELIVERY_NEW_SINCE_UNIX=since,
                        CAS_ORIGIN=pilot.ORIGIN, CAS_MINT_URL=pilot.ISSUER,
                        CAS_DIRECT_CASHU_ENABLED="yes" if source else "no",
                        CAS_WALLET_API_ORIGIN="https://wallet.lightning-goats.com")
    if source and pilot.BOTH:
        trial.policy["CAS_GUEST_AUTOMATIC_SINCE_UNIX"] = trial.policy["CAS_GUEST_SINCE_UNIX"]


def history(trial, action):
    guest_fixture.run(action, source=guest.DATABASE, target=guest.DATABASE, domain=DOMAIN,
                      directory=trial.directory, socket=trial.db)


def bindings(db):
    # Active state and Direct consent must change on reconstruction. Require
    # row-for-row equality of both identities and all encrypted route versions.
    rows = guest.sql(db, "SELECT json_agg(a ORDER BY pubkey) FROM account a;"
                     "SELECT json_agg(array[domain,name,encode(owner,'hex'),kind,guest_since::text] "
                     "ORDER BY name) FROM address;"
                     "SELECT json_agg(r ORDER BY owner,version) FROM wallet_route r")
    return fingerprint(rows)


def enroll(client, owner, name, request, version=0):
    address = name+"@"+DOMAIN
    result = guest.signed_post(client, owner, "/api/v1/account/challenge", {
        "wallet_request": request, "expected_version": version,
        "expected_address": address, "disclose_direct_request": False,
    })
    assert result["address"] == address and result["route_version"] == version+1


class Source:
    def __init__(self, dest):
        self.dest = dest
        self.routes = None
        self.pending = None

    def observe_return(self, body, promise):
        assert pilot.INTERRUPTED and self.pending is None
        output, = body["outputs"]
        assert output["amount"] == 1
        self.pending = [output["id"], output["B_"], promise]

    def fund(self, trial, base, services, requests):
        assert self.routes is None and len(set(requests)) == len(requests) == 2
        self.routes = list(map(fingerprint, requests))
        with ExitStack() as stack:
            first, second, payer, fixed_check, guest_check = [
                stack.enter_context(guest.connect(trial.root, base, i)) for i in (2, 3, 4, 5, 6)]
            enroll(first, trial.owner, "first", requests[0])
            guest.invoice(payer, "first", origin=pilot.ORIGIN)
            trial.adapter.settlement_requests.put_nowait(1)
            guest.wait_for(lambda: trial.issued(1), services, "first payment")
            first_id, = guest.listing(fixed_check, trial.owner)
            original = guest.export(fixed_check, trial.owner, first_id["operation"], issuer=pilot.ISSUER)
            trial.incumbent = first_id
            trial.incumbent_digest = guest.commitment(original)
            guest.step("physical backup before any guest or Direct consent")
            trial.before = guest.backup(trial.db, "before")
            enroll(second, trial.guest, "second", requests[1])
            for client, owner, name in ((first, trial.owner, "first"), (second, trial.guest, "second")):
                guest.signed_post(client, owner, "/api/v1/account/direct-cashu/challenge",
                                  {"alias": name, "route_version": 1, "enabled": True}, no_content=True)
            assert guest.sql(trial.db, "SELECT count(*) FROM direct_cashu_route") == "2"
            # Never give the guest a second spendable source during Direct.
            # With automatic access enabled, defer the ordinary receipt
            # until after the grant is revoked and both profiles are closed.
            count = 1 if pilot.BOTH else 2
            if not pilot.BOTH:
                guest.invoice(payer, "second", origin=pilot.ORIGIN)
            guest.invoice(payer, "second", guest.zap(trial.guest, trial.signer), origin=pilot.ORIGIN)
            trial.pause.touch()
            trial.adapter.settlement_requests.put_nowait(count)
            guest.wait_for(lambda: trial.issued(count+1), services, "original guest receipts")
            ids = guest.sql(trial.db, "SELECT operation FROM personal_payment WHERE guest_since IS NOT NULL "
                            "ORDER BY zap_event IS NOT NULL").splitlines()
            assert len(ids) == count and {item["operation"] for item in guest.listing(guest_check, trial.guest)} == set(ids)
            receipts = [guest.export(guest_check, trial.guest, op, issuer=pilot.ISSUER) for op in ids]
            trial.receipts = {op: guest.commitment(batch) for op, batch in zip(ids, receipts, strict=True)}
            return [original, *receipts]

    def freeze(self, trial, base, services, request):
        guest.step("freeze verified encrypted browser backups and rotate guest")
        assert request["routes"] == self.routes
        assert len(set(request["references"])) == len(request["references"]) == (1 if pilot.INTERRUPTED else 2)
        assert bool(request.get("pending")) == pilot.INTERRUPTED
        if pilot.INTERRUPTED:
            assert isinstance(request["pending"], str) and self.pending
            request["return_output"] = self.pending
        for field in ("stale", "current", "passwords", "bindings"):
            assert len(request[field]) == 2 and all(isinstance(value, str) and value for value in request[field])
        assert trial.pause.exists()
        if pilot.BOTH:
            original = pilot.fund_guest(trial, base, services)
            operation = guest.sql(trial.db, "SELECT operation FROM guest_automatic_inbox")
            trial.receipts[operation] = guest.commitment(original)
            assert guest.sql(trial.db, "SELECT count(*) FROM guest_automatic_permission") == "1"
        assert len(trial.receipts) == len(set(trial.receipts.values())) == 2
        with guest.connect(trial.root, base, 8) as client:
            enroll(client, trial.guest, "second", guest.request(trial.latest, issuer=pilot.ISSUER), 1)
        assert guest.sql(trial.db, "SELECT count(*) FROM wallet_route") == "3"
        if pilot.BOTH:
            assert guest.sql(trial.db, "SELECT count(*) FROM guest_automatic_inbox") == "0"
        history(trial, "capture")
        request["binding_history"] = bindings(trial.db)
        request["since"] = trial.policy["CAS_DELIVERY_NEW_SINCE_UNIX"]
        with (self.dest / "browser.json").open("x") as f:
            json.dump(request, f)


def capture(root, dest, binary, fallback):
    guest.step("capture original signer, vault and address bindings")
    with paired.services(root, binary, fallback) as (trial, db, witness):
        policy(trial, source=True, since=str(int(time.time())-2))
        with guest.disposable_postgres(root, guest.PG, binary.parent), \
                guest.ingress(root, binary.parent, canonical=True) as base, \
                guest.local_status(root, trial.adapter.mint, canonical=True) as status:
            trial.migrate(32 if pilot.BOTH else 31)
            with ExitStack() as stack:
                spent = pilot.exercise(trial, base, db, witness, stack, status, binding=Source(dest))
                assert spent == CAPTURE_SPENT
        registry, reserve = paired.save_state(trial.adapter)
    assert (dest/"browser.json").is_file()
    paired.snapshot(db, dest/"issuer.sqlite3")
    paired.reconcile(dest/"issuer.sqlite3", registry, reserve, witness, spent=CAPTURE_SPENT)
    paired.save_cut(root, dest, trial, registry, reserve, witness, (trial.before,), IDENTITIES)
    print("PASS fixed credit, return", "reserved" if pilot.INTERRUPTED else "completed",
          "and revoked, two original obligations, pre-invitation backup")


def verify_identity(trial, browser):
    assert bindings(trial.db) == browser["binding_history"]
    assert guest.sql(trial.db, "SELECT count(*) FROM address WHERE guest_since IS NOT NULL AND NOT active") == "1"
    for table in ("direct_cashu_consent", "direct_cashu_route", "public_profile"):
        assert guest.sql(trial.db, "SELECT count(*) FROM "+table) == "0"
    assert guest.sql(trial.db, "SELECT count(*) FROM address WHERE active") == "1"
    if pilot.BOTH:
        assert guest.sql(trial.db, "SELECT count(*) FROM guest_automatic_permission") == "0"
        assert guest.sql(trial.db, "SELECT count(*) FROM guest_automatic_inbox") == "0"


def reconstruct(trial, browser):
    guest.step("authenticated pre-invitation replay")
    db = trial.db
    assert trial.issued(1)
    assert guest.sql(db, "SELECT count(*) FROM account") == "1"
    assert guest.sql(db, "SELECT count(*) FROM wallet_route") == "1"
    assert guest.sql(db, "SELECT count(*) FROM direct_cashu_consent") == "0"
    op = next(iter(trial.receipts))
    trial.restore(op, ok=False)
    history(trial, "restore")
    verify_identity(trial, browser)
    trial.restore(op, ok=False, CAS_GUEST_FREE_ALIAS="other")
    assert guest.sql(db, "SELECT count(*) FROM personal_payment") == "1"
    for operation in trial.receipts:
        trial.restore(operation)
        trial.restore(operation)
    assert trial.issued(1) and trial.pause.exists()
    # No edge is present while reconciling obligations. No new enrollment.
    with ExitStack() as stack:
        claimant = trial.claimant(stack)
        guest.wait_for(lambda: trial.issued(3), {"claimant": claimant}, "two original obligations")
    trial.check_operations(restored=True)
    verify_identity(trial, browser)
    print("PASS pre-guest checkpoint, original two signers and three encrypted routes, no renewed Direct consent")


def manual_sets(trial, base):
    guest.step("recognize only the original proof sets")
    batches = {}
    with guest.connect(trial.root, base, 14) as client:
        assert client.post("/api/v1/account/challenge").status_code == 404
        for path in ("/api/v1/direct-cashu/second", "/.well-known/lnurlp/second",
                     "/lnurlp/second/callback?amount=15000"):
            assert client.get(path).status_code == 404
        fixed = trial.incumbent["operation"]
        assert [item["operation"] for item in guest.listing(client, trial.owner)] == [fixed]
        guest.export(client, trial.owner, fixed, 409)
        guest.export(client, trial.guest, fixed, 404)
    with guest.connect(trial.root, base, 15) as client, guest.connect(trial.root, base, 18) as other:
        assert {item["operation"] for item in guest.listing(client, trial.guest)} == set(trial.receipts)
        for operation, commitment in trial.receipts.items():
            guest.export(other, trial.owner, operation, 404)
            batch = guest.export(client, trial.guest, operation, issuer=pilot.ISSUER)
            assert guest.commitment(batch) == commitment
            members = tuple(sorted(map(proof_history.spent, batch)))
            assert members not in batches
            batches[members] = batch
    assert len(batches) == 2
    return batches


def recover_wallets(trial, base, db, witness, browser):
    batches = manual_sets(trial, base)
    owners = (trial.owner, trial.guest)
    mint = trial.adapter.mint
    phase = "stale"
    initial = paired.save_state(trial.adapter)
    redeemed = []
    restored = delivered = False
    assert bool(browser.get("return_output")) == bool(browser.get("pending")) == pilot.INTERRUPTED
    if pilot.INTERRUPTED:
        assert witness["promises"].count(browser["return_output"][2]) == 1

    def check(count):
        assert len(redeemed) == count and len(batches) == 2-count
        assert paired.save_state(trial.adapter) == initial
        paired.reconcile(db, *initial, witness, spent=CAPTURE_SPENT + int(delivered) + 15*count)
        for batch in batches.values():
            assert all(wallet_state(mint, p) == "UNSPENT" for p in batch)
        for batch in redeemed:
            assert all(wallet_state(mint, p) == "SPENT" for p in batch)
        verify_identity(trial, browser)

    def rpc(request):
        nonlocal phase, restored, delivered
        op = request["op"]
        if op == "start":
            return {"phase": "replay", "owners": list(map(guest.pub, owners)),
                    "signer": guest.pub(trial.signer), "backup": browser}
        if op == "sign":
            assert request["index"] in (0, 1)
            return pilot.sign(owners[request["index"]], request["event"])
        if op == "verified":
            assert request["phase"] == phase
            if phase == "current":
                assert restored == pilot.INTERRUPTED and not delivered
            if phase == "delivered":
                assert restored and delivered
            check({"stale": 0, "current": 0, "delivered": 0, "claiming": 2, "final": 2}[phase])
            phase = {"stale": "current", "current": "delivered" if pilot.INTERRUPTED else "claiming",
                     "delivered": "claiming", "claiming": "final", "final": "done"}[phase]
            return True
        assert op == "http"
        path, method, body = request["path"], request["method"], request.get("body")
        assert (method == "GET" and re.fullmatch(r"/v1/(info|keys|keysets|keys/[a-f0-9]{16,66})", path)
                or method == "POST" and path in {"/v1/checkstate", "/v1/swap", "/v1/restore"})
        if path == "/v1/restore":
            assert phase == "current" and pilot.INTERRUPTED and not restored and request["wallet"] == 1
            keyset, blinded, expected = browser["return_output"]
            wanted, = body["outputs"]
            assert (wanted["id"], wanted["amount"], wanted["B_"]) == (keyset, 1, blinded)
            response = mint.post(path, json=body)
            assert response.is_success
            result = response.json()
            output, = result["outputs"]
            signature, = result["signatures"]
            assert (output["id"], output["amount"], output["B_"]) == (keyset, 1, blinded)
            assert (signature["id"], signature["amount"]) == (keyset, 1)
            assert proof_history.promise(None, 0, keyset, 1, blinded, signature["C_"]) == expected
            restored = True
            check(0)
            print("PASS recovered the original return output, no new signing or redemption")
            return result
        if path == "/v1/swap" and phase == "delivered":
            assert restored and not delivered and request["wallet"] == 0
            coin, = body["inputs"]
            output, = body["outputs"]
            assert coin["amount"] == output["amount"] == 1 and json.loads(coin["secret"])[0] == "P2PK"
            assert wallet_state(mint, coin) == "UNSPENT"
            response = mint.post(path, json=body)
            assert response.is_success and wallet_state(mint, coin) == "SPENT"
            delivered = True
            check(0)
            return response.json()
        if path == "/v1/swap":
            assert phase == "claiming" and request["wallet"] == 1
            members = tuple(sorted(map(proof_history.spent, body["inputs"])))
            assert members in batches and sum(output["amount"] for output in body["outputs"]) == 15
        response = mint.request(method, path, json=body)
        assert response.is_success
        if path == "/v1/swap":
            redeemed.append(batches.pop(members))
            check(len(redeemed))
        return response.json()

    guest.step("fresh profiles against reconstructed addresses")
    check(0)
    run_driver(["node", "wallet/agent/pilot-inbox.mjs", base, trial.root/"server.crt"], rpc)
    assert phase == "done" and restored == delivered == pilot.INTERRUPTED
    check(2)
    with guest.connect(trial.root, base, 16) as client:
        for operation in trial.receipts:
            guest.export(client, trial.guest, operation, 409)
    trial.check_operations(restored=True)


def replay(root, src, binary, fallback):
    guest.step("recover the source issuer and signer bindings")
    browser = paired.read(src/"browser.json")
    registry, reserve = paired.read(src/"adapter.json"), paired.read(src/"reserve.json")
    paired.reconcile(src/"issuer.sqlite3", registry, reserve, paired.read(src/"history.json"), spent=CAPTURE_SPENT)
    with paired.services(root, binary, fallback, src) as (trial, db, witness):
        paired.restore_cut(root, src, trial, IDENTITIES)
        policy(trial, source=False, since=browser["since"])
        with guest.recovered(trial.before) as postgres:
            trial.db = postgres
            reconstruct(trial, browser)
            if pilot.BOTH:
                assert "CAS_GUEST_AUTOMATIC_SINCE_UNIX" not in trial.policy
                trial.binary = trial.fallback  # compatible #104 inbox and web
                print("PASS one original guest permission, none after pre-guest reconstruction")
            with guest.ingress(root, binary.parent, canonical=True) as base, \
                    guest.local_status(root, trial.adapter.mint, canonical=True), trial.services(fallback=True):
                recover_wallets(trial, base, db, witness, browser)
        assert paired.inventory(root/"journal") == paired.inventory(src/"journal")
        assert paired.save_state(trial.adapter) == (registry, reserve)
    paired.reconcile(db, registry, reserve, witness, spent=49)
    if pilot.INTERRUPTED:
        with paired.reopened(root, root / "mint", reserve):
            paired.reconcile(db, registry, reserve, witness, spent=49)
        print("PASS final cold issuer restart with the same spent inputs and issued outputs")
    print("PASS one recovered cluster, 15/30 spendable, 45 backed, 45 outstanding, 3 original issuances, 0 fees, 0 reserve sends")


if __name__ == "__main__":
    paired.main(capture, replay)
