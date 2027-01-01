"""Disposable, zero-rate, coupled recovery. Invoke packaged-guest.sh --paired only.

The reserve and private quote bridge are fixtures. Use an empty network
namespace. Nothing from either disposable identity or store may be printed.
"""
from contextlib import ExitStack, closing, contextmanager
from hashlib import sha256
import json
import multiprocessing
import os
from pathlib import Path
from queue import Queue
from shutil import copyfile, copytree
import sqlite3
import sys
from tempfile import TemporaryDirectory
import uuid

from coincurve import PrivateKey

import packaged_guest as guest
from application_mint import background, fixture_credentials, prepare_mint_support, private_adapter
from attended_mint import AttendedAdapter, claimant_credentials, start_journal, stop_process
from mint_acceptance import Fixture, TEST_SIGNER, start_mint, wallet_state


# The test controls settlement. Do not grant an initial reserve balance.
class FundedAdapter(AttendedAdapter):
    def record_fixture_settlement(self):
        super().record_fixture_settlement()
        reserve = self.server.reserve
        reserve.balance = sum(reply["amount_sat"] for _, reply in reserve.receives.values()
                              if reply["payment_hash"] in reserve.paid)


def snapshot(source, target):
    assert not target.exists()
    with closing(sqlite3.connect(source.as_uri()+"?mode=ro", uri=True)) as live, \
            closing(sqlite3.connect(target)) as copy:
        live.backup(copy)
        assert copy.execute("PRAGMA integrity_check").fetchall() == [("ok",)]


def inventory(root):
    files = {}
    for path in sorted(root.rglob("*")):
        assert not path.is_symlink()
        if not path.is_dir():
            assert path.is_file()
            files[str(path.relative_to(root))] = sha256(path.read_bytes()).hexdigest()
    return guest.commitment(files)


def reconcile(db, registry, reserve, spent=0):
    # Reconcile identity *and* amounts. Matching aggregates can hide a lost
    # operation and a different payment of exactly the same denomination.
    assert len(registry["issued"]) == len(set(registry["issued"])) == 3
    assert set(registry["quotes"]) == set(registry["issued"])
    assert reserve["attempts"] == 0 and not reserve["sends"]
    assert len(reserve["receives"]) == len(reserve["paid"]) == 3
    funding = {reply["payment_hash"]: reply["amount_sat"]
               for request, reply in reserve["receives"].values()
               if request["amount_sat"] == reply["amount_sat"] == 15}
    assert len(funding) == 3
    assert set(funding) == set(registry["settled_at"]) == set(reserve["paid"])
    assert sum(funding.values()) == reserve["balance"] == 45
    for request, quote in registry["quotes"].values():
        ident = str(uuid.uuid5(uuid.NAMESPACE_URL, "lightning-goats/mint/receive/"+quote["quote"]))
        assert ident in reserve["receives"]
        original, reply = reserve["receives"][ident]
        assert original["operation_id"] == reply["operation_id"] == ident
        assert original["description"]["description_hash"] == request["description_hash"]
        assert original["description"]["claim_pubkey"] == request["claim_pubkey"]
        assert (reply["invoice"], reply["payment_hash"]) == (quote["request"], quote["payment_hash"])
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
        assert conn.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        rows = conn.execute("SELECT quote, checking_id, amount, upper(state) FROM mint_quotes").fetchall()
        expected = {("cas-"+op, quote["payment_hash"], 15, "ISSUED")
                    for op, (request, quote) in registry["quotes"].items()
                    if request["operation"] == quote["operation"] == op
                    and request["amount_sat"] == 15 and quote["quote"] == "cas-"+op}
        assert len(rows) == len(expected) == 3 and set(rows) == expected
        assert {row[1] for row in rows} == set(funding)
        assert conn.execute("SELECT id, input_fee_ppk, balance, fees_paid FROM keysets "
                            "WHERE active OR balance!=0 OR fees_paid!=0").fetchall() == [
            (registry["keyset"], 0, 45, 0)]
        assert conn.execute("SELECT coalesce(sum(amount),0) FROM proofs_used").fetchone() == (spent,)
        assert conn.execute("SELECT sum(amount) FROM promises WHERE c_ IS NOT NULL").fetchone() == (45+spent,)
        for table in ("proofs_pending", "melt_quotes"):
            assert conn.execute("SELECT count(*) FROM "+table).fetchone() == (0,)


def refuse(label, *inputs):
    try:
        reconcile(*inputs)
    except AssertionError:
        print("PASS", label, "refused")
    else:
        raise AssertionError("inconsistent checkpoint accepted")


def save_state(adapter):
    reserve = adapter.reserve
    return (
        dict(quotes=adapter.quotes, issued=adapter.issued, settled_at=adapter.settled_at,
             keyset=adapter.keyset),
        dict(receives=reserve.receives, paid=sorted(reserve.paid), balance=reserve.balance,
             sends=reserve.sends, attempts=reserve.pay_attempts),
    )


def read(path):
    return json.loads(path.read_bytes())


class Paired(guest.Rehearsal):
    rate = 0

    def history(self, *, capture=False, complete=False):
        super().history(capture=capture, complete=complete)
        if capture:
            # Valid earlier SQLite backup, taken after the two new invoices
            # but before their synthetic settlements. It must be rejected.
            snapshot(self.root / "mint/db/mint.sqlite3", self.root / "old.sqlite3")


@contextmanager
def services(root, binary, fallback, restore=None):
    fixture_credentials(root)
    state = root / "mint"
    state.mkdir()
    db = state / "db/mint.sqlite3"
    if restore:
        db.parent.mkdir()
        copyfile(restore / "issuer.sqlite3", db)
        copyfile(restore / "issuer-seed", root / "mint-seed")
        copytree(restore / "journal", root / "journal", dirs_exist_ok=True)

    with ExitStack() as stack:
        start_journal(binary, root, stack)
        reserve = stack.enter_context(Fixture(root / "reserve.sock"))
        reserve.balance = 0
        if restore:
            funding = read(restore / "reserve.json")
            reserve.receives = funding["receives"]
            reserve.paid = set(funding["paid"])
            reserve.balance = funding["balance"]
        stack.enter_context(background(reserve))
        process, mint = start_mint(state, root / "mint.sock", root / "reserve.sock", root, input_fee_ppk=0)
        stack.callback(stop_process, process)
        stack.callback(mint.close)
        adapter = stack.enter_context(private_adapter(root, mint, reserve, FundedAdapter))
        adapter.exact_issuer = False
        adapter.settlement_requests = Queue(maxsize=1)
        if restore:
            registry = read(restore / "adapter.json")
            assert adapter.keyset == registry["keyset"]
            adapter.quotes = registry["quotes"]
            adapter.issued = registry["issued"]
            adapter.settled_at = registry["settled_at"]
        origin = f"https://127.0.0.1:{adapter.server_port}/"
        config = dict(CAS_MINT_PRIVATE_ORIGIN=origin, CAS_JOURNAL_ORIGIN=origin,
                      CAS_INVOICE_KEY=PrivateKey(bytes.fromhex(TEST_SIGNER)).public_key.format().hex(),
                      claimant_provider_credentials=str(claimant_credentials(root)))
        trial = Paired(adapter, config, binary, fallback, binary.parent / "tools/postgres")
        yield trial, db


KEYS = ("owner", "guest", "signer", "first_key", "original", "latest")
ROLES = ("web", "claimant", "recover", "inbox", "offline")
HISTORY = ("backup", "signers", "snapshot.age", "snapshot.age.sig", "pinned")


def capture(root, dest, binary, fallback):
    guest.step("zero-rate capture")
    with services(root, binary, fallback) as (trial, db):
        with guest.disposable_postgres(root, guest.PG, binary.parent), \
                guest.ingress(root, binary.parent) as endpoint, guest.local_status(root, trial.adapter.mint):
            trial.initial(endpoint)
        # The CAS writers have stopped. No new settlement, rotation or claim.
        registry, funding = save_state(trial.adapter)
    guest.step("cold checkpoint")
    snapshot(db, dest / "issuer.sqlite3")
    reconcile(dest / "issuer.sqlite3", registry, funding)
    refuse("intact stale issuer", root / "old.sqlite3", registry, funding)
    refuse("short backing", dest / "issuer.sqlite3", registry, {**funding, "balance": 44})
    crossed = dict(funding["receives"])
    first, second, _ = crossed
    crossed[first], crossed[second] = crossed[second], crossed[first]
    refuse("equal-value mismatched funding", dest / "issuer.sqlite3", registry,
           {**funding, "receives": crossed})
    for label, value in (("adapter", registry), ("reserve", funding)):
        (dest / (label+".json")).write_text(json.dumps(value))
    copyfile(root / "mint-seed", dest / "issuer-seed")
    copytree(root / "journal", dest / "journal")
    assert {p.stem for p in (dest / "journal").glob("*.json")} == set(registry["issued"])
    for name in HISTORY:
        copyfile(root / name, dest / name)
    for checkpoint in (trial.before, trial.bound):
        copytree(checkpoint, dest / checkpoint.name)
    for role in ROLES:
        target = dest / role
        target.mkdir()
        for key in trial.dirs[role].glob("*-key"):
            assert key.is_file() and not key.is_symlink()
            copyfile(key, target / key.name)

    # Keep only synthetic wallet identities, lock keys and receipt
    # commitments. Neither receipt nor a pre-existing proof is the source
    # of a later redemption. All transport credentials are regenerated.
    (dest / "fixture.json").write_text(json.dumps(dict(
        keys={name: getattr(trial, name).to_hex() for name in KEYS},
        guest_since=trial.policy["CAS_GUEST_SINCE_UNIX"], receipts=trial.receipts,
        incumbent=trial.incumbent["operation"], digest=trial.incumbent_digest,
    )))


def replay(root, src, binary, fallback):
    guest.step("fresh issuer, journal and service credentials")
    registry = read(src / "adapter.json")
    funding = read(src / "reserve.json")
    reconcile(src / "issuer.sqlite3", registry, funding)
    with services(root, binary, fallback, src) as (trial, db):
        for name in HISTORY:
            copyfile(src / name, root / name)
        trial.pause.touch()
        for role in ROLES:
            for key in (src / role).iterdir():
                copyfile(key, trial.dirs[role] / key.name)
        wallet = read(src / "fixture.json")
        for name in KEYS:
            setattr(trial, name, PrivateKey.from_hex(wallet["keys"][name]))
        trial.policy.update(CAS_FIXED_FREE_OWNER=guest.pub(trial.owner),
                            CAS_GUEST_FREE_OWNER=guest.pub(trial.guest),
                            CAS_GUEST_SINCE_UNIX=wallet["guest_since"])
        trial.claim["CAS_RECEIPT_PUBLIC_KEY"] = guest.pub(trial.signer)
        trial.receipts = wallet["receipts"]
        trial.incumbent = {"operation": wallet["incumbent"]}
        trial.incumbent_digest = wallet["digest"]
        trial.before = copytree(src / "before", root / "before")
        trial.bound = copytree(src / "bound", root / "bound")
        with guest.local_status(root, trial.adapter.mint) as status:
            trial.replay(status)
        assert save_state(trial.adapter) == (registry, funding)
        assert inventory(root / "journal") == inventory(src / "journal")
        assert sum(item["amount"] for item in trial.credits) == 30
    guest.step("post-redemption issuer restart")
    reconcile(db, registry, funding, spent=30)
    refuse("stale spent-proof history despite unchanged totals", src / "issuer.sqlite3",
           registry, funding, 30)
    with ExitStack() as stack:
        # Reopen the advanced ledger. Never re-open a second old issuer
        # against the same operation after either original receipt was spent.
        for name in ("reserve.sock", "mint.sock"):
            (root / name).unlink(missing_ok=True)
        reserve = stack.enter_context(Fixture(root / "reserve.sock"))
        reserve.receives = funding["receives"]
        reserve.paid = set(funding["paid"])
        reserve.balance = funding["balance"]
        stack.enter_context(background(reserve))
        process, mint = start_mint(root / "mint", root / "mint.sock", root / "reserve.sock",
                                   root, input_fee_ppk=0)
        stack.callback(stop_process, process)
        stack.callback(mint.close)
        assert all(wallet_state(mint, item) == "UNSPENT" for item in trial.credits)
        assert len(reserve.receives) == 3 and reserve.pay_attempts == 0
    reconcile(db, registry, funding, spent=30)
    print("PASS issuer restart, 3 original receipts, 30 guest sats spendable and 15 incumbent sats, "
          "45 fixture reserve, 45 issuer liability, 0 fees, 0 external dispatches")


def phase(action, folder, binary, fallback, control):
    os.umask(0o077)
    try:
        with TemporaryDirectory(prefix="pair-") as work:
            action(Path(work), folder, binary, fallback)
        # Capture returns its reference outside the disposable recovery set.
        # The source databases and original working identities are now gone.
        control.send(inventory(folder))
    except Exception as error:
        trace = []
        current = sys.exc_info()[2]
        while current:
            trace.append(Path(current.tb_frame.f_code.co_filename).name+":"+str(current.tb_lineno))
            current = current.tb_next
        print("FAIL", guest.stage, type(error).__name__, " ".join(trace[-6:]), file=sys.stderr)
        sys.exit(1)


def main():
    if not __debug__ or os.getuid() == 0 or os.environ.get("CAS_TEST_GUEST_RECOVERY") != "1":
        raise RuntimeError("disposable unprivileged fixture required")
    support, binary, fallback = map(Path, sys.argv[1:])
    prepare_mint_support(support)
    ctx = multiprocessing.get_context("spawn")
    with TemporaryDirectory(prefix="cut-") as work:
        folder = Path(work)

        def invoke(action):
            with ExitStack() as stack:
                incoming, outgoing = ctx.Pipe(duplex=False)
                stack.enter_context(incoming)
                stack.enter_context(outgoing)
                child = ctx.Process(target=phase, args=(action, folder, binary, fallback, outgoing))
                child.start()
                outgoing.close()
                child.join()
                if child.exitcode:
                    sys.exit(1)
                return incoming.recv()

        pin = invoke(capture)
        assert inventory(folder) == pin
        print("PASS capture exited, recovery set intact, starting a fresh process")
        after = invoke(replay)
        assert after == pin
        print("PASS original paired recovery set unchanged")


if __name__ == "__main__":
    main()
