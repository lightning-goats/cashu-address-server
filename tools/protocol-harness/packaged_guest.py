"""Two physical checkpoints, native services, disposable identities and a private mint.

Nothing from the journal, wallet, certificates or SQL results may enter logs.
Run via packaged-guest.sh in the disconnected fixture.
"""
import base64
from contextlib import ExitStack, contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler
import json
import os
from pathlib import Path
import secrets
from shutil import copytree
from socketserver import ThreadingUnixStreamServer
import ssl
import subprocess
import sys
import time
from urllib.parse import urlsplit
from uuid import UUID

import bolt11
from cashu.core.base import NUT10Option, PaymentRequest, Transport
from cashu.core.nuts import nut18, nut26
from coincurve import PrivateKey
import httpx

from application_mint import background, disposable_postgres, ingress
from attended_cas import signed_post, unix_client, wait_for
from attended_mint import fixture, stop_process
import guest_fixture
from mint_acceptance import encode_outputs, expect, new_outputs, proof, wallet_state

ORIGIN = "https://addresses.example.com"
MINT = "https://mint.example.com"
RELAY = "wss://relay.example.com"
DATABASE = "cashu_address"
PG = Path(os.environ["CAS_TEST_PG_BIN"])
stage = "starting"


def step(value):
    global stage
    stage = value


def run(*args, env=None, ok=True):
    result = subprocess.run(args, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    if (result.returncode == 0) != ok:
        # Only expose a fixed command classification, never its data.
        raise AssertionError(Path(args[0]).name)
    return result.stdout


def sql(root, query, *, role="fixture", ok=True):
    return run(PG / "psql", "-XqAtw", "-h", root, "-U", role, "-d", DATABASE,
               "-v", "ON_ERROR_STOP=1", "-c", query, ok=ok).decode().strip()


def backup(root, label):
    snapshot = root / label
    run(PG / "pg_basebackup", "-h", root, "-U", "fixture", "-D", snapshot,
        "--checkpoint=fast", "--wal-method=stream", "--manifest-checksums=SHA256")
    run(PG / "pg_verifybackup", snapshot)
    return snapshot


@contextmanager
def recovered(snapshot):
    # Never open the original backup for writing. Verify streamed WAL, too.
    run(PG / "pg_verifybackup", snapshot)
    db = snapshot.with_name(snapshot.name+"-copy")
    copytree(snapshot, db)
    socket = snapshot.with_name(snapshot.name+"-socket")
    socket.mkdir(mode=0o700)
    run(PG / "pg_ctl", "-w", "-D", db, "-l", socket / "pg.log", "start",
        "-o", f"-c listen_addresses='' -c unix_socket_directories='{socket}'")
    try:
        yield socket
    finally:
        run(PG / "pg_ctl", "-w", "-D", db, "-m", "immediate", "stop")


class StatusHandler(BaseHTTPRequestHandler):
    # One NUT-07 request only. No mint administration or off-host access.
    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.path == "/v1/checkstate" and self.headers["Host"] == self.server.hostname
        assert not self.headers.get("Authorization")
        length = int(self.headers["Content-Length"])
        assert 0 < length <= 8192
        query = json.loads(self.rfile.read(length))
        assert set(query) == {"Ys"} and 1 <= len(query["Ys"]) <= 64
        reply = expect(self.server.mint.post(self.path, json=query))
        self.server.count += 1
        if self.server.on_status:
            callback, self.server.on_status = self.server.on_status, None
            callback()
        if self.server.pending_sets:
            self.server.pending_sets -= 1
            for state in reply["states"]:
                state["state"] = "PENDING"
        elif self.server.fault == "pending":
            reply["states"][0]["state"] = "PENDING"
        elif self.server.fault == "short":
            reply["states"].pop()
        body = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextmanager
def local_status(root, mint, *, canonical=False):
    if canonical:
        # A disposable, private CA in the disconnected test network only.
        import socket
        assert [name for _, name in socket.if_nameindex()] == ["lo"]
    hostname = "mint.lightning-goats.com" if canonical else "mint.example.com"
    name = root / "status.sock"
    run("openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-subj", "/CN="+hostname, "-keyout", root / "status.key",
        "-out", root / "status.csr")
    (root / "status.ext").write_text(f"subjectAltName=DNS:{hostname}\nextendedKeyUsage=serverAuth\n")
    run("openssl", "x509", "-req", "-in", root / "status.csr", "-days", "1",
        "-CA", root / "ca.crt", "-CAkey", root / "ca.key", "-CAcreateserial",
        "-extfile", root / "status.ext", "-out", root / "status.crt")
    with ThreadingUnixStreamServer(str(name), StatusHandler) as server:
        server.hostname = hostname
        server.mint, server.count, server.fault = mint, 0, None
        server.pending_sets = 0
        server.on_status = None
        name.chmod(0o600)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(root / "status.crt", root / "status.key")
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        with background(server):
            yield server


def pub(key):
    return key.public_key_xonly.format().hex()


def request(key, issuer=MINT):
    transport = nut26._encode_nostr_target(PrivateKey().public_key_xonly.format(), [RELAY])
    return nut18.serialize(PaymentRequest(
        i="bound-"+secrets.token_hex(12), u="sat", s=False, m=[issuer],
        t=[Transport(t="nostr", a=transport, g=[["n", "17"]])],
        nut10=NUT10Option(k="P2PK", d=key.public_key.format().hex()),
    ))


def zap(owner, signer):
    key = PrivateKey()
    tags = [["p", pub(owner)], ["P", pub(signer)], ["amount", "15000"], ["relays", RELAY]]
    timestamp = int(time.time())
    fields = [0, pub(key), timestamp, 9734, tags, ""]
    digest = hashlib.sha256(json.dumps(fields, separators=(",", ":")).encode()).digest()
    return json.dumps(dict(id=digest.hex(), pubkey=pub(key), created_at=timestamp,
                           kind=9734, tags=tags, content="", sig=key.sign_schnorr(digest).hex()),
                      separators=(",", ":"))


def connect(root, base, identity):
    ctx = ssl.create_default_context(cafile=str(root / "ca.crt"))
    transport = httpx.HTTPTransport(verify=ctx, local_address="127.0.0."+str(identity))
    return httpx.Client(base_url=base, transport=transport, timeout=15, trust_env=False, follow_redirects=False)


def bind(client, owner, alias, key, version=0, *, reject=False):
    result = signed_post(client, owner, "/api/v1/account/challenge", {
        "wallet_request": request(key), "expected_version": version,
        "expected_address": alias+"@addresses.example.com", "disclose_direct_request": False,
    }, expected_error=401 if reject else None)
    if not reject:
        assert result["address"] == alias+"@addresses.example.com" and result["route_version"] == version+1


def listing(client, owner):
    return signed_post(client, owner, "/api/v1/inbox/challenge", {}, {"action": "list"})["payments"]


def export(client, owner, operation, error=None, *, issuer=MINT):
    result = signed_post(client, owner, "/api/v1/inbox/challenge", {"operation": operation},
                         {"action": "export"}, expected_error=error)
    if error:
        return
    return exported_proofs(result, issuer)


def exported_proofs(result, issuer=MINT):
    assert result["sats"] == 15 and result["token"].startswith("cashuA")
    payload = json.loads(base64.urlsafe_b64decode(result["token"][6:]))
    entry, = payload["token"]
    assert entry["mint"].rstrip("/") == issuer and payload["unit"] == "sat"
    assert sum(p["amount"] for p in entry["proofs"]) == 15
    return entry["proofs"]


def invoice(client, name, event=None, *, origin=ORIGIN):
    meta = client.get("/.well-known/lnurlp/"+name).json()
    assert meta["tag"] == "payRequest" and meta["callback"].startswith(origin+"/")
    params = {"amount": 15000}
    if event:
        params["nostr"] = event
    response = client.get(urlsplit(meta["callback"]).path, params=params)
    decoded = bolt11.decode(response.json()["pr"])
    assert decoded.amount_msat == 15000
    return decoded.payment_hash


def redeem(mint, proofs, key, wrong, rate):
    current = expect(mint.get("/v1/keys"))["keysets"][0]
    assert current["input_fee_ppk"] == rate and rate in (0, 100)
    denominations = [2, 4, 8] if rate else [1, 2, 4, 8]

    def inputs(owner):
        return [{**item, "witness": json.dumps({"signatures": [
            owner.sign_schnorr(hashlib.sha256(item["secret"].encode()).digest()).hex(),
        ]})} for item in proofs]

    outputs, factors = new_outputs(current["id"], denominations)
    data = {"outputs": encode_outputs(outputs)}
    expect(mint.post("/v1/swap", json={**data, "inputs": inputs(wrong)}), 400)
    assert all(wallet_state(mint, item) == "UNSPENT" for item in proofs)
    response = expect(mint.post("/v1/swap", json={**data, "inputs": inputs(key)}))
    credit = [proof(sig, material, current["keys"])
              for sig, material in zip(response["signatures"], factors, strict=True)]
    assert sum(item["amount"] for item in credit) == sum(denominations)
    assert all(wallet_state(mint, item) == "UNSPENT" for item in credit)
    assert all(wallet_state(mint, item) == "SPENT" for item in proofs)
    outputs, _ = new_outputs(current["id"], denominations)
    expect(mint.post("/v1/swap", json={"inputs": inputs(key), "outputs": encode_outputs(outputs)}), 400)
    return credit


def commitment(proofs):
    # Retain a comparison value only. Recovery must fetch the original proofs.
    return hashlib.sha256(json.dumps(proofs, sort_keys=True).encode()).hexdigest()


class Rehearsal:
    rate = 100

    def __init__(self, adapter, mint, binary, fallback, directory):
        self.adapter, self.root = adapter, adapter.root
        self.binary, self.fallback, self.directory = binary, fallback, directory
        self.db = self.root
        self.owner, self.guest, self.signer = PrivateKey(), PrivateKey(), PrivateKey()
        self.first_key, self.original, self.latest = PrivateKey(), PrivateKey(), PrivateKey()
        self.pause = self.root / "pause"
        self.policy = {
            "CAS_ORIGIN": ORIGIN, "CAS_MINT_URL": MINT, "CAS_APPROVED_RELAYS": RELAY,
            "CAS_FIXED_FREE_OWNER": pub(self.owner), "CAS_FIXED_FREE_ALIAS": "first",
            "CAS_GUEST_FREE_OWNER": pub(self.guest), "CAS_GUEST_FREE_ALIAS": "second",
            "CAS_GUEST_SINCE_UNIX": str(int(time.time())-2),
            "CAS_ROUTE_KEY_ID": "fixture",
        }
        self.claim = {
            "CAS_MINT_PRIVATE_ORIGIN": mint["CAS_MINT_PRIVATE_ORIGIN"],
            "CAS_JOURNAL_ORIGIN": mint["CAS_JOURNAL_ORIGIN"],
            "CAS_INVOICE_KEY": mint["CAS_INVOICE_KEY"],
            "CAS_ADMISSION_PAUSE_FILE": str(self.pause),
            "CAS_NETWORK": "bitcoin", "CAS_MIN_MSAT": "2000", "CAS_MAX_MSAT": "50000",
            "CAS_INVOICE_MAX_AGE_SECS": "900", "CAS_PAYMENT_KEY_ID": "fixture",
            "CAS_RECEIPT_PUBLIC_KEY": pub(self.signer), "CAS_RECEIPT_RELAYS": RELAY,
        }
        self.dirs = {"claimant": Path(mint["claimant_provider_credentials"])}
        route = {"route-key": secrets.token_bytes(32)}
        delivery = {"delivery-handoff-key": secrets.token_bytes(32)}
        payments = {**route, **delivery, "payment-key": secrets.token_bytes(32),
                    "receipt-handoff-key": secrets.token_bytes(32)}
        for role, credentials in {
            "web": route, "claimant": payments, "recover": payments,
            "inbox": {**delivery, "inbox-status-ca": (self.root / "ca.crt").read_bytes()},
            "offline": {**delivery, "inbox-status-ca": (self.root / "wrong-ca.crt").read_bytes()},
        }.items():
            folder = self.dirs.setdefault(role, self.root / role)
            folder.mkdir(mode=0o700, exist_ok=True)
            for name, data in credentials.items():
                (folder / name).write_bytes(data)
        for name, source in {"mint-ca": "ca.crt", "recovery-mint-client": "recovery.pem",
                             "recovery-mint-token": "mint-lookup-token"}.items():
            (self.dirs["recover"] / name).symlink_to(self.root / source)
        os.environ["CAS_TEST_MINT_ROOT"] = str(self.root)

    def env(self, role, directory=None, **settings):
        env = {**os.environ, "CAS_DB_USER": "cas_"+role, "CAS_DB_SOCKET": str(self.db),
               "CAS_DB_NAME": DATABASE, "CAS_DB_MAX_CONNECTIONS": "1", **self.policy, **settings}
        if directory:
            env["CREDENTIALS_DIRECTORY"] = str(self.dirs[directory])
        return env

    def service(self, stack, executable, command, env, endpoint):
        if endpoint.is_socket():
            endpoint.unlink()
        log = stack.enter_context((self.root / (command+".log")).open("ab"))
        proc = subprocess.Popen([executable, command], env=env, stdin=subprocess.DEVNULL,
                                stdout=log, stderr=log)
        stack.callback(stop_process, proc)
        wait_for(endpoint.is_socket, {command: proc}, command+" startup", timeout=8)
        return proc

    def claimant(self, stack):
        claimant, ops = self.root / "claimant.sock", self.root / "ops.sock"
        if ops.is_socket():
            ops.unlink()
        env = self.env("claimant", "claimant", **self.claim, CAS_CLAIMANT_ENDPOINT=str(claimant),
                       CAS_CLAIMANT_OPS_ENDPOINT=str(ops))
        return self.service(stack, self.binary, "claimant", env, claimant)

    @contextmanager
    def services(self, *, fallback=False, wrong_ca=False):
        with ExitStack() as stack:
            processes = {}
            settings = {"CAS_INBOX_UPSTREAM": str(self.root / "inbox.sock"),
                        "CAS_EDGE_ENDPOINT": str(self.root / "edge.sock")}
            if not fallback:
                claimant, ops = self.root / "claimant.sock", self.root / "ops.sock"
                processes["claimant"] = self.claimant(stack)
                settings.update(CAS_CLAIMANT_UPSTREAM=str(claimant), CAS_ENROLLMENT_ENABLED="yes")
                if not self.pause.exists():
                    with unix_client(ops) as client:
                        wait_for(lambda: client.get("/ready").is_success, processes, "ready")
            else:
                assert self.pause.exists()
                settings["CAS_ENROLLMENT_ENABLED"] = "no"
            env = self.env("inbox", "offline" if wrong_ca else "inbox",
                           CAS_INBOX_ENDPOINT=settings["CAS_INBOX_UPSTREAM"],
                           CAS_INBOX_STATUS_SOCKET=str(self.root / "status.sock"))
            processes["inbox"] = self.service(stack, self.binary, "inbox", env, self.root / "inbox.sock")
            env = self.env("web", None if fallback else "web", **settings)
            processes["web"] = self.service(stack, self.fallback if fallback else self.binary,
                                            "serve", env, self.root / "edge.sock")
            with unix_client(self.root / "edge.sock") as client:
                wait_for(lambda: client.get("/healthz").status_code == 204, processes, "edge")
            yield processes

    def restore(self, operation, *, ok=True, **policy):
        record = self.root / "journal" / (str(UUID(operation))+".json")
        assert record.is_file()
        env = self.env("claimant", "recover", **self.claim, CAS_RECOVERY_IMPORT_FILE=str(record), **policy)
        return run(self.binary, "recover-record", env=env, ok=ok)

    def issued(self, total):
        return sql(self.db, "SELECT count(*) FROM personal_issuance") == str(total)

    def history(self, *, capture=False, complete=False):
        guest_fixture.run("capture" if capture else "restore", source=DATABASE, target=DATABASE,
                          directory=self.directory, socket=self.db, complete=complete)

    def migrate(self, version):
        step("schema and native roles")
        run(self.binary, "migrate", env=self.env("migrate"))
        run(PG / "psql", "-Xqw", "-h", self.db, "-U", "cas_migrate", "-d", DATABASE,
            "-v", "ON_ERROR_STOP=1", "-f", self.binary.parent / "deploy/native/roles.sql")
        assert sql(self.db, "SELECT max(version) FROM _sqlx_migrations WHERE success") == str(version)

    def initial(self, base, *, automatic=None):
        self.migrate(32 if automatic else 31)
        with self.services() as processes, ExitStack() as stack:
            first, second, other, payer, next_device = [
                stack.enter_context(connect(self.root, base, i)) for i in (2, 3, 4, 5, 6)]
            step("first signed enrollment and payment")
            bind(first, self.owner, "first", self.first_key)
            hashes = {invoice(payer, "first")}
            self.adapter.settlement_requests.put_nowait(1)
            wait_for(lambda: self.issued(1), processes, "incumbent issuance")
            step("incumbent listing")
            self.incumbent, = listing(first, self.owner)
            assert self.incumbent["issued"]
            step("incumbent NUT-07 export")
            self.incumbent_digest = commitment(export(first, self.owner, self.incumbent["operation"]))
            step("physical checkpoint before guest binding")
            self.before = backup(self.db, "before")
            step("guest eligibility")
            bind(other, PrivateKey(), "second", self.original, reject=True)
            bind(other, self.guest, "first", self.original, reject=True)
            bind(second, self.guest, "second", self.original)
            self.bound = backup(self.db, "bound")
            step("paused admission")
            self.pause.touch()
            denied = payer.get("/lnurlp/second/callback", params={"amount": 15000}).json()
            assert denied["status"] == "ERROR" and "pr" not in denied and len(self.adapter.quotes) == 1
            self.pause.unlink()
            step("ordinary and zap")
            hashes.add(invoice(payer, "second"))
            hashes.add(invoice(payer, "second", zap(self.guest, self.signer)))
            assert len(hashes) == 3
            self.pause.touch()
            if automatic:
                automatic.before_rotation(self, base, processes)
            step("guest rotation and independent encrypted history")
            bind(second, self.guest, "second", self.latest, version=1)
            self.history(capture=True)
            if automatic:
                automatic.after_rotation(self, base)
            else:
                self.adapter.settlement_requests.put_nowait(2)
                wait_for(lambda: self.issued(3), processes, "both issuances")
            step("first guest collection")
            items = listing(next_device, self.guest)
            assert len(items) == 2 and all(p["issued"] and p["paid"] for p in items)
            self.receipts = {p["operation"]: commitment(export(next_device, self.guest, p["operation"])) for p in items}
            assert all(op in self.adapter.issued for op in self.receipts)
            self.check_operations(restored=False)
            print("PASS packaged HTTPS enrollment, eligibility, pause, ordinary payment and zap, rotation, three native issuances")

    def check_operations(self, *, restored):
        assert sql(self.db, "SELECT count(*) FROM personal_issuance") == "3"
        assert sql(self.db, "SELECT count(*) FROM wallet_route") == "3"
        assert sql(self.db, "SELECT count(*) FROM address WHERE kind='free'") == "2"
        assert sql(self.db, "SELECT count(*) FROM personal_payment WHERE guest_since IS NOT NULL "
                   "AND route_version=1 AND paid_at IS NOT NULL AND delivery_admitted_at IS NULL") == "2"
        assert sql(self.db, "SELECT count(*) FROM personal_payment WHERE guest_since IS NOT NULL "
                   "AND zap_event IS NOT NULL") == "1"
        assert sql(self.db, "SELECT count(*) FROM owner_payment_inbox WHERE guest_since IS NOT NULL "
                   "AND automatic_admitted_at IS NOT NULL") == "0"
        if restored:
            assert sql(self.db, "SELECT count(*) FROM personal_payment WHERE restore_only AND guest_since IS NOT NULL") == "2"
            assert sql(self.db, "SELECT count(*) FROM personal_payment_job j JOIN personal_payment p USING(operation) "
                       "WHERE p.guest_since IS NOT NULL AND j.kind IN ('zap_receipt','private_delivery') "
                       "AND next_attempt_at='infinity'") == "3"
        for query in ["SELECT operation FROM personal_payment", "SELECT encrypted_proofs FROM personal_issuance"]:
            sql(self.db, query, role="cas_inbox", ok=False)
        assert len(self.adapter.issued) == len(self.adapter.quotes) == 3
        assert self.adapter.reserve.pay_attempts == 0 and not self.adapter.errors

    def replay(self, status, *, automatic=None):
        assert self.pause.exists()
        op = next(iter(self.receipts))
        for snap in (self.bound, self.before):
            bound = snap == self.bound
            step("reopen verified "+snap.name+" backup")
            with recovered(snap) as db, ingress(self.root, self.binary.parent) as base:
                self.db = db
                assert self.issued(1)
                assert sql(db, "SELECT count(*) FROM wallet_route") == ("2" if bound else "1")
                if not bound:
                    step("unwitnessed replay refused")
                    self.restore(op, ok=False)
                    assert sql(db, "SELECT count(*) FROM personal_payment") == "1"
                if bound:
                    step("hold a conflicting copy")
                    # A suspension learned after the checkpoint must not be
                    # undone by a signed archive or a repeated import.
                    run(PG / "createdb", "-h", db, "-U", "fixture", "-T", DATABASE, "conflict")
                    run(PG / "psql", "-Xqw", "-h", db, "-U", "fixture", "-d", "conflict",
                        "-v", "ON_ERROR_STOP=1", "-c", "UPDATE account SET suspended_at=now() "
                        "WHERE pubkey=(SELECT owner FROM address WHERE guest_since IS NOT NULL)")
                    guest_fixture.run("restore", target="conflict", directory=self.directory,
                                      socket=db, complete=True, refuse=True)
                    assert run(PG / "psql", "-XqAtw", "-h", db, "-U", "fixture", "-d", "conflict",
                               "-c", "SELECT count(*) FROM wallet_route;"
                               "SELECT count(*) FROM account WHERE suspended_at IS NOT NULL").splitlines() == [b"2", b"1"]
                step("authenticated route history "+snap.name)
                self.history(complete=bound)
                assert sql(db, "SELECT count(*) FROM wallet_route") == "3"
                assert sql(db, "SELECT count(*) FROM address WHERE active") == "1"
                assert sql(db, "SELECT count(*) FROM direct_cashu_consent") == "0"
                step("wrong policy and mint outage")
                self.restore(op, ok=False, CAS_GUEST_SINCE_UNIX="1")
                self.restore(op, ok=False, CAS_GUEST_FREE_ALIAS="other")
                (self.root / "mint-disconnected").touch()
                self.restore(op, ok=False)
                (self.root / "mint-disconnected").unlink()
                assert sql(db, "SELECT count(*) FROM personal_payment") == "1"
                step("recover-record "+snap.name)
                for operation in self.receipts:
                    self.restore(operation)
                    self.restore(operation)
                assert self.issued(1)
                assert sql(db, "SELECT count(*) FROM personal_payment") == "3"
                step("restore original promises "+snap.name)
                with self.services() as processes:
                    wait_for(lambda: self.issued(3), processes, "restore-only issuance")
                for operation in self.receipts:
                    self.restore(operation)
                self.check_operations(restored=True)
                step("wrong trust anchor")
                count = status.count
                with self.services(fallback=True, wrong_ca=True), connect(self.root, base, 10) as client:
                    export(client, self.guest, op, 503)
                assert status.count == count
                step("fallback "+snap.name)
                with self.services(fallback=True), ExitStack() as stack:
                    if automatic:
                        automatic.after_recovery(self, base)
                    first, second, outsider, incomplete, original, replay = [
                        stack.enter_context(connect(self.root, base, i)) for i in (11, 12, 13, 14, 15, 16)]
                    for path in ["/.well-known/lnurlp/second","/lnurlp/second/callback?amount=15000",
                                 "/api/v1/direct-cashu/second"]:
                        assert not first.get(path).is_success
                    assert not first.post("/api/v1/account/challenge").is_success
                    step("preserve incumbent and isolate owners")
                    assert commitment(export(first, self.owner, self.incumbent["operation"])) == self.incumbent_digest
                    export(first, self.owner, op, 404)
                    export(outsider, self.guest, self.incumbent["operation"], 404)
                    export(outsider, PrivateKey(), op, 401)
                    step("hold uncertain proofs")
                    status.fault = "short"
                    export(incomplete, self.guest, op, 503)
                    status.fault = "pending"
                    export(incomplete, self.guest, op, 409)
                    status.fault = None
                    step("original guest delivery "+snap.name)
                    assert {p["operation"] for p in listing(second, self.guest)} == set(self.receipts)
                    recovered_proofs = {}
                    for operation, digest in self.receipts.items():
                        proofs = export(second, self.guest, operation)
                        assert commitment(proofs) == digest
                        assert export(original, self.guest, operation) == proofs
                        recovered_proofs[operation] = proofs
                    self.check_operations(restored=True)
                    print("PASS",snap.name,"streamed WAL and backup, complete inactive route history, duplicate replay, TLS refusal, fallback, both owner exports")
                    if not bound:
                        step("redeem once under historical lock")
                        self.credits = []
                        for operation, proofs in recovered_proofs.items():
                            self.credits.extend(redeem(self.adapter.mint, proofs, self.original, self.latest, self.rate))
                            export(replay, self.guest, operation, 409)
                        self.check_operations(restored=True)
                        net = 14 if self.rate else 15
                        print(f"PASS 2 original guest receipts redeemed once each, 15 gross to {net} net each at {self.rate} ppk, spent export denied")


def main():
    if not __debug__ or os.getuid() == 0:
        raise RuntimeError("disposable unprivileged fixture required")
    support, binary, fallback = map(Path, sys.argv[1:])
    directory = binary.parent / "tools/postgres"
    assert (directory / "guest-history.py").is_file()
    step("loopback fixture")
    with fixture(support, binary, 0) as (adapter, mint), local_status(adapter.root, adapter.mint) as status:
        trial = Rehearsal(adapter, mint, binary, fallback, directory)
        with disposable_postgres(adapter.root, PG, binary.parent), ingress(adapter.root, binary.parent) as endpoint:
            trial.initial(endpoint)
        step("verified physical checkpoints")
        trial.replay(status)
        assert len(adapter.issued) == 3 and adapter.reserve.pay_attempts == 0 and not adapter.errors
    print("PASS 3 original issuances, 0 reissues, no outgoing reserve payments")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        lines = []
        current = sys.exc_info()[2]
        while current:
            lines.append(Path(current.tb_frame.f_code.co_filename).name+":"+str(current.tb_lineno))
            current = current.tb_next
        print("FAIL", stage, type(error).__name__, " ".join(lines[-6:]), file=sys.stderr)
        sys.exit(1)
