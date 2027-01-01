"""Bridge the CAS client contract to a pinned, disposable Nutshell process."""
from contextlib import ExitStack, contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time
from unittest.mock import patch

import bolt11
from cashu.core.base import TokenV3
from coincurve import PrivateKey, PublicKeyXOnly
import httpx
from mnemonic import Mnemonic

import mint_acceptance
from direct_issuance import FEE_PPK, QUOTE_PATH, redeem
from mint_acceptance import Fixture, PROJECT_TOKEN, TEST_SIGNER, expect, start_mint

PROJECT = Path(__file__).resolve().parents[2]
PRIVATE = "/private/cas/v1/"
SHORT_EXPIRY_SECONDS = 10
KEYSET_INACTIVE = 12002


def received_proofs(content, classpath):
    payload = json.loads(content)
    if not classpath:
        return payload["proofs"]
    decoded = subprocess.run(
        ["java", "-cp", classpath, "ReceiveCodecKt"], input=content, text=True,
        stdout=subprocess.PIPE, check=True, timeout=10,
    )
    request_id, serialized = decoded.stdout.splitlines()
    assert request_id == payload["id"]
    token = TokenV3.deserialize(serialized)
    assert token.mints == [payload["mint"]]
    assert token.unit == payload["unit"] == "sat"
    proofs = [proof.to_dict(include_dleq=True) for proof in token.proofs]
    assert proofs == payload["proofs"]
    return proofs

# Installed only into the copied mint launcher on the disposable Unix socket.
KEYSET_CONTROL = """
from cashu.core.base import Unit

@app.post("/fixture/rotate-keyset")
async def fixture_rotate_keyset():
    keyset = await ledger.rotate_next_keyset(Unit.sat, input_fee_ppk=int(os.environ["MINT_INPUT_FEE_PPK"]))
    return {"id": keyset.id}

@app.post("/fixture/restore-keyset/{keyset_id}")
async def fixture_restore_keyset(keyset_id: str):
    for keyset in ledger.keysets.values():
        if keyset.unit == Unit.sat:
            keyset.active = keyset.id == keyset_id
            await ledger.crud.update_keyset(keyset=keyset, db=ledger.db)
    return {"id": keyset_id}
"""


def short_first_payment_invoice():
    original = mint_acceptance.invoice
    shortened = False

    def issue(sats, **kwargs):
        nonlocal shortened
        signed, preimage = original(sats, **kwargs)
        if shortened or kwargs.get("digest") is None:
            return signed, preimage
        decoded = bolt11.decode(signed)
        tags = bolt11.Tags([
            bolt11.Tag(bolt11.TagChar.expire_time, SHORT_EXPIRY_SECONDS)
            if tag.char == bolt11.TagChar.expire_time else tag
            for tag in decoded.tags
        ])
        invoice = bolt11.Bolt11(decoded.currency, decoded.date, tags, decoded.amount_msat)
        shortened = True
        return bolt11.encode(invoice, private_key=TEST_SIGNER), preimage

    return patch.object(mint_acceptance, "invoice", issue)


def verified_receipt_hash(receipt):
    serialized = json.dumps([
        0, receipt["pubkey"], receipt["created_at"], receipt["kind"], receipt["tags"], receipt["content"],
    ], separators=(",", ":"), ensure_ascii=False).encode()
    digest = hashlib.sha256(serialized).digest()
    assert digest.hex() == receipt["id"] and receipt["kind"] == 9735
    assert PublicKeyXOnly(bytes.fromhex(receipt["pubkey"])).verify(bytes.fromhex(receipt["sig"]), digest)
    tags = {tag[0]: tag[1] for tag in receipt["tags"]}
    signed = bolt11.decode(tags["bolt11"])
    assert signed.description_hash == hashlib.sha256(tags["description"].encode()).hexdigest()
    request = json.loads(tags["description"])
    assert request["kind"] == 9734 and tags["P"] == request["pubkey"]
    return signed.payment_hash


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, payload, status=200):
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.dispatch()

    def do_PUT(self):
        self.dispatch()

    def do_POST(self):
        self.dispatch()

    def dispatch(self):
        try:
            lookup = (self.command == "GET" and self.path.startswith(PRIVATE + "quotes/")
                      and self.path.endswith("/recovery"))
            journal = self.path.startswith(PRIVATE + "recovery/")
            role = "recovery" if lookup else "journal" if journal else "claimant"
            if self.connection.getpeercert()["subject"] != ((("commonName", f"cas-fixture-{role}"),),):
                return self.reply({}, 403)
            expected = self.server.authorization
            if lookup:
                expected = self.server.lookup_authorization
            elif journal:
                expected = self.server.journal_authorization
            if self.headers.get("Authorization") != expected:
                return self.reply({}, 401)
            if not journal:
                self.record_fixture_settlement()
                # The reserve can settle while the claimant receives no mint
                # response. Leave the journal route available during this test.
                if (self.server.root / "mint-disconnected").is_file():
                    self.server.disconnected_requests += 1
                    (self.server.root / "mint-disconnected-count").write_text(str(self.server.disconnected_requests))
                    self.close_connection = True
                    return
            raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            payload, status = self.handle_request(raw)
            if status is None:
                self.close_connection = True
                return
            self.reply(payload, status)
        except Exception as error:
            self.server.errors.append(error)
            self.reply({}, 500)

    def record_fixture_settlement(self):
        server = self.server
        for name in ("settlement", "stock-settlement"):
            confirmation = server.root / name
            recorded = server.root / f"{name}-recorded"
            if not confirmation.is_file() or recorded.exists():
                continue
            payment_hashes = set(confirmation.read_text().splitlines())
            known_hashes = {quote["payment_hash"] for _, quote in server.quotes.values()}
            assert payment_hashes == known_hashes - server.settled_at.keys()
            settled_at = int(time.time())
            for payment_hash in payment_hashes:
                server.reserve.paid.add(payment_hash)
                server.settled_at[payment_hash] = settled_at
            recorded.write_text(str(settled_at))

    def handle_request(self, raw):
        server = self.server
        mint = server.mint
        if self.path == PRIVATE + "recovery/ready" and self.command == "GET":
            response = server.journal.get(self.path, headers={
                "Authorization": server.journal_authorization,
            })
            return response.json() if response.status_code == 200 else {}, response.status_code
        if self.path.startswith(PRIVATE + "recovery/") and self.command == "PUT":
            return self.append_journal(raw)
        if self.path.startswith(PRIVATE + "keysets/"):
            return self.keyset()
        if not self.path.startswith(PRIVATE + "quotes/"):
            return {}, 404

        operation, _, action = self.path.removeprefix(PRIVATE + "quotes/").partition("/")
        if self.command == "PUT" and not action:
            return self.create_quote(operation, raw)
        original, quote = server.quotes[operation]
        if self.command == "GET" and action == "recovery":
            status = expect(mint.get(f"/v1/mint/quote/bolt11/{quote['quote']}"))
            return {"quote": quote, "settled_at": server.settled_at.get(quote["payment_hash"]),
                    "issued": status["state"].upper() == "ISSUED"}, 200
        if self.command == "GET" and not action:
            payment_hash = quote["payment_hash"]
            status = expect(mint.get(f"/v1/mint/quote/bolt11/{quote['quote']}"))
            settled = status["state"].upper() in ("PAID", "ISSUED")
            return {
                "operation": operation, "quote": quote["quote"], "payment_hash": payment_hash,
                "settled": settled, "settled_at": server.settled_at[payment_hash] if settled else None,
            }, 200
        if self.command == "POST" and action == "restore":
            outputs = json.loads(raw)
            assert outputs == original["outputs"]
            if (server.root / "restore-missing").is_file():
                return {"outputs": [], "signatures": []}, 200
            promises = expect(mint.post("/v1/restore", json={"outputs": outputs}))
            if server.lost_issuance_reply is not None and operation == server.lost_issuance_reply[0]:
                restored_outputs = [
                    {field: output[field] for field in ("amount", "id", "B_")}
                    for output in promises["outputs"]
                ]
                assert restored_outputs == outputs, "restored blinded outputs changed"
                assert promises["signatures"] == server.lost_issuance_reply[1], "restored signatures changed"
                partial = server.root / "partial-restore-sent"
                if not partial.exists():
                    assert len(outputs) > 1
                    partial.write_text(operation)
                    return {key: promises[key][:-1] for key in ("outputs", "signatures")}, 200
                (server.root / "lost-issuance-restored").touch()
            return {key: promises[key] for key in ("outputs", "signatures")}, 200
        if self.command == "PUT" and action == "issuance":
            claim = json.loads(raw)
            assert claim["outputs"] == original["outputs"]
            assert operation not in server.issued
            response = mint.post("/v1/mint/bolt11", json={**claim, "quote": quote["quote"]})
            if response.status_code == 400 and response.json().get("code") == KEYSET_INACTIVE:
                assert (server.root / "rotate-keyset").is_file()
                assert not (server.root / "restore-keyset").is_file()
                (server.root / "inactive-keyset-rejected").touch()
                return {}, 503
            issued = expect(response)
            server.issued.append(operation)
            if ((server.root / "drop-issuance-reply").is_file() and server.lost_issuance_reply is None
                    and len(claim["outputs"]) > 1):
                server.lost_issuance_reply = operation, issued["signatures"]
                (server.root / "issuance-reply-dropped").touch()
                return None, None
            return {"outputs": claim["outputs"], "signatures": issued["signatures"]}, 200
        return {}, 404

    def append_journal(self, raw):
        server = self.server
        response = server.journal.put(self.path, content=raw, headers={
            "Authorization": server.journal_authorization, "Content-Type": "application/json",
        })
        ack = response.json()
        if (server.root / "drop-journal-ack").is_file() and server.lost_journal_ack is None:
            assert response.status_code == 200
            operation = ack["operation"]
            assert operation not in server.quotes
            assert (server.root / "journal" / f"{operation}.json").is_file()
            server.lost_journal_ack = operation, raw, ack
            (server.root / "journal-ack-dropped").touch()
            return None, None
        if server.lost_journal_ack is not None and self.path.endswith("/" + server.lost_journal_ack[0]):
            assert response.status_code == 200
            assert (raw, ack) == server.lost_journal_ack[1:], "journal retry changed the record or acknowledgment"
            (server.root / "journal-ack-restored").touch()
        return ack, response.status_code

    def keyset(self):
        server = self.server
        mint = server.mint
        rotate = server.root / "rotate-keyset"
        rotated = server.root / "rotated-keyset"
        restore = server.root / "restore-keyset"
        restored = server.root / "restored-keyset"
        if rotate.is_file() and not rotated.exists():
            replacement = expect(mint.post("/fixture/rotate-keyset"))["id"]
            assert replacement != server.keyset
            rotated.write_text(replacement)
        if restore.is_file() and not restored.exists():
            assert rotated.is_file()
            assert expect(mint.post(f"/fixture/restore-keyset/{server.keyset}"))["id"] == server.keyset
            restored.touch()
        path = self.path.removeprefix(PRIVATE + "keysets/")
        if path == "active":
            keyset = expect(mint.get("/v1/keys"))["keysets"][0]
            expected = rotated.read_text() if rotated.is_file() and not restored.is_file() else server.keyset
            assert keyset["id"] == expected
        else:
            assert path == server.keyset
            keyset = expect(mint.get(f"/v1/keys/{path}"))["keysets"][0]
        return {name: keyset[name] for name in ("id", "unit", "input_fee_ppk", "keys")}, 200

    def create_quote(self, operation, raw):
        server = self.server
        original = json.loads(raw)
        assert original["operation"] == operation and original["keyset_id"] == server.keyset
        assert (server.root / "journal" / f"{operation}.json").is_file()
        if server.lost_journal_ack is not None and operation == server.lost_journal_ack[0]:
            assert (server.root / "journal-ack-restored").is_file()
        prior = server.quotes.get(operation)
        if prior is not None:
            if prior[0] != original:
                return {}, 409
            if operation != server.lost_mint_quote:
                return prior[1], 200
        receives_before = len(server.reserve.receives)
        quote = expect(server.mint.post(QUOTE_PATH, json={
            "request_id": operation, **{key: original[key] for key in ("amount_sat", "description_hash", "claim_pubkey")},
        }, headers={"Authorization": "Bearer " + PROJECT_TOKEN}))
        assert quote["quote"] == "cas-" + operation
        signed = bolt11.decode(quote["request"])
        response = {
            "operation": operation, "quote": quote["quote"], "request": quote["request"],
            "payment_hash": signed.payment_hash, "claim_pubkey": quote["pubkey"],
            "commitment": hashlib.sha256(b"cas-mint-quote-v1" + raw).hexdigest(),
        }
        if prior is not None:
            assert prior[1] == response, "mint returned a different quote after the lost reply"
            assert len(server.reserve.receives) == receives_before
            (server.root / "mint-quote-restored").touch()
            return response, 200
        server.quotes[operation] = original, response
        drop = server.root / "drop-mint-quote"
        if drop.is_file() and original["description_hash"] == drop.read_text():
            assert server.lost_mint_quote is None
            server.lost_mint_quote = operation
            (server.root / "mint-quote-reply-dropped").touch()
            return None, None
        return response, 200


@contextmanager
def background(server):
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield
    finally:
        server.shutdown()
        thread.join(timeout=10)


@contextmanager
def disposable_postgres(root, binaries, project=PROJECT):
    data = root / "db"
    subprocess.run([binaries / "initdb", "-D", data, "-U", "fixture", "--no-locale",
                    "--encoding=UTF8", "--auth-local=trust"], check=True, stdout=subprocess.DEVNULL)
    pg_ctl = binaries / "pg_ctl"
    subprocess.run([pg_ctl, "-D", data, "-l", root / "postgres.log", "-w", "start",
                    "-o", f"-c listen_addresses='' -c unix_socket_directories='{root}'"],
                   check=True, stdout=subprocess.DEVNULL)
    try:
        subprocess.run([binaries / "psql", "-X", "-q", "-h", root, "-U", "fixture",
                        "-d", "postgres", "-f", project / "deploy/native/create-db.sql"],
                       check=True, stdout=subprocess.DEVNULL)
        yield f"postgresql://fixture@localhost/postgres?host={root}"
    finally:
        subprocess.run([pg_ctl, "-D", data, "-m", "immediate", "-w", "stop"],
                       check=True, stdout=subprocess.DEVNULL)


@contextmanager
def ingress(root, project=PROJECT, *, canonical=False):
    guest = os.environ.get("CAS_TEST_GUEST_RECOVERY") == "1"
    if canonical:
        assert guest and [name for _, name in socket.if_nameindex()] == ["lo"]
    tls = " ssl" if guest else ""
    certificates = (f"ssl_certificate {root}/server.crt; ssl_certificate_key {root}/server.key;"
                    if guest else "")
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    config = root / "nginx.conf"
    config.write_text(f"""
worker_processes 1;
pid {root}/nginx.pid;
error_log {root}/nginx.log;
events {{ worker_connections 64; }}
http {{
    access_log off;
    client_body_temp_path {root}/body;
    proxy_temp_path {root}/proxy;
    include {project}/deploy/ingress/http.conf;
    map $uri $cas_legacy_lnurl {{ default 0; }}
    upstream cas_edge_origin {{ server unix:{root}/edge.sock; }}
    upstream cas_legacy_origin {{ server unix:{root}/unused.sock; }}
    server {{
        listen 127.0.0.1:{port}{tls};
        {certificates}
        server_name {"lightning-goats.com" if canonical else "addresses.example.com"};
        include {project}/deploy/ingress/server.conf;
    }}
}}
""")
    process = subprocess.Popen(["nginx", "-p", str(root), "-c", str(config), "-g", "daemon off;"])
    try:
        deadline = time.monotonic() + 10
        while True:
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=1):
                    break
            except ConnectionRefusedError:
                assert process.poll() is None and time.monotonic() < deadline, "Nginx failed to start"
                time.sleep(.05)
        yield f"{'https' if guest else 'http'}://127.0.0.1:{port}"
    finally:
        if process.poll() is None:
            process.terminate()
        process.wait(timeout=10)


def prepare_mint_support(support, *, keyset_controls=False):
    # Preserve upstream semantics. Match the CAS quote namespace only in the copied fixture.
    for path, old, new in (
        ("lg_mint.py", 'f"goats-{payload.request_id}"', 'f"cas-{payload.request_id}"'),
        ("cashu/mint/ledger.py", 'startswith("goats-")', 'startswith(("goats-", "cas-"))'),
    ):
        source = support / path
        original = source.read_text()
        assert original.count(old) == 1
        source.write_text(original.replace(old, new))
    if keyset_controls:
        launcher = support / "lg_mint.py"
        original = launcher.read_text()
        entrypoint = 'if __name__ == "__main__":'
        assert original.count(entrypoint) == 1
        launcher.write_text(original.replace(entrypoint, KEYSET_CONTROL + "\n\n" + entrypoint))


def fixture_credentials(root):
    (root / "journal").mkdir(mode=0o700)
    (root / "mint-seed").write_text(Mnemonic("english").generate(strength=128))
    (root / "project-quote-token").write_text(PROJECT_TOKEN)
    (root / "mint-lookup-token").write_text(secrets.token_hex(24))
    subprocess.run([PROJECT / "tools/private-tls/credentials.sh", root], check=True)


@contextmanager
def private_adapter(root, mint, reserve, handler=Adapter):
    current = expect(mint.get("/v1/keys"))["keysets"][0]
    with HTTPServer(("127.0.0.1", 0), handler) as server:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(root / "server.crt", root / "server.key")
        context.load_verify_locations(root / "ca.crt")
        context.verify_mode = ssl.CERT_REQUIRED
        server.socket = context.wrap_socket(server.socket, server_side=True)
        server.root, server.mint, server.reserve = root, mint, reserve
        server.authorization = "Bearer " + (root / "token").read_text().strip()
        server.journal_authorization = "Bearer " + (root / "journal-token").read_text().strip()
        server.lookup_authorization = "Bearer " + (root / "mint-lookup-token").read_text().strip()
        server.keyset, server.keys = current["id"], current["keys"]
        server.errors, server.quotes, server.settled_at, server.issued = [], {}, {}, []
        server.lost_issuance_reply = None
        server.lost_journal_ack = None
        server.lost_mint_quote = None
        server.disconnected_requests = 0
        with httpx.Client(transport=httpx.HTTPTransport(uds=str(root / "journal.sock")),
                          base_url="http://journal", timeout=5) as journal, background(server):
            server.journal = journal
            yield server


def run(support, test_binary, pg_bin):
    prepare_mint_support(support, keyset_controls=True)
    with TemporaryDirectory(prefix="cas-mint-") as raw, ExitStack() as stack:
        root = Path(raw)
        fixture_credentials(root)
        guest = os.environ.get("CAS_TEST_GUEST_RECOVERY") == "1"
        if not guest:
            stack.enter_context(short_first_payment_invoice())
        reserve = stack.enter_context(Fixture(root / "reserve.sock"))
        stack.enter_context(background(reserve))
        balance_before = reserve.balance
        mint_root = root / "mint"
        mint_root.mkdir()
        process, mint = start_mint(mint_root, root / "mint.sock", root / "reserve.sock", root, input_fee_ppk=FEE_PPK)
        stack.callback(process.wait, timeout=10)
        stack.callback(process.terminate)
        stack.callback(mint.close)
        with private_adapter(root, mint, reserve) as server:
            with disposable_postgres(root, pg_bin) as database, ingress(root) as edge:
                result = subprocess.run([test_binary, "--ignored", "--nocapture"], timeout=90, env={
                    **os.environ, "CAS_TEST_MINT_ROOT": str(root), "CAS_TEST_NATIVE_DATABASE": database,
                    "CAS_TEST_NATIVE_EDGE": edge, "CAS_TEST_MINT_ORIGIN": f"https://127.0.0.1:{server.server_port}/",
                    "CAS_TEST_INVOICE_KEY": PrivateKey(bytes.fromhex(TEST_SIGNER)).public_key.format().hex(),
                    "CAS_TEST_PYTHON": sys.executable,
                    "CAS_TEST_PG_BIN": str(pg_bin),
                })
                if server.errors:
                    raise AssertionError("disposable CAS mint adapter failed") from server.errors[0]
                result.check_returncode()
            if guest:
                assert len(server.quotes) == len(server.issued) == len(reserve.receives) == 3
                assert set(server.issued) == set(server.quotes)
                assert reserve.pay_attempts == 0 and reserve.balance == balance_before
                print("PASS 3 unique original issuances, 0 reissues, 0 reserve payments")
                return
            payments = json.loads((root / "wallets.json").read_text())
            count = 6 if os.environ.get("CAS_TEST_STOCK_WALLET_REQUEST_FILE") else 4
            assert len(server.quotes) == len(server.issued) == len(reserve.receives) == count
            assert len(payments) == 3
            assert sum("replayed_payload" in payment for payment in payments) == 1
            assert set(server.issued) == set(server.quotes)
            _, first_quote = next(iter(server.quotes.values()))
            first_invoice = bolt11.decode(first_quote["request"])
            assert first_invoice.expiry == SHORT_EXPIRY_SECONDS
            assert server.settled_at[first_invoice.payment_hash] > first_invoice.date + first_invoice.expiry
            receipts = json.loads((root / "receipts.json").read_text())
            assert len(receipts) == 2
            receipt_hashes = {verified_receipt_hash(receipt) for receipt in receipts}
            assert len(receipt_hashes) == 2 and receipt_hashes <= reserve.paid
            received_amounts = []
            android_codec = os.environ.get("CAS_TEST_ANDROID_RECEIVE_CLASSPATH")
            for payment in payments:
                recipient = PrivateKey(bytes.fromhex(payment["recipient"]))
                wrong = [PrivateKey(bytes.fromhex(key)) for key in payment["wrong"]]
                proofs = received_proofs(payment["payload"], android_codec)
                replayed_payload = payment.get("replayed_payload")
                replayed = received_proofs(replayed_payload, android_codec) if replayed_payload else None
                face = sum(proof["amount"] for proof in proofs)
                received_amounts.append(face)
                redeem(mint, server.keyset, server.keys, proofs, recipient, wrong, face - 1,
                       replayed=replayed)
            assert sorted(received_amounts) == [2, 15, 15]
            assert reserve.pay_attempts == 0 and reserve.balance == balance_before
    print("With CAS stopped, disposable Nutshell rejected the replacement key and redeemed the 2-sat minimum and both 15-sat zaps for 1, 14, and 14 sats with the original key.")
    print("Nutshell redeemed the refreshed gift once and rejected the original evicted gift's proofs with fresh swap outputs.")
    if android_codec:
        print("The pinned Android receive codec converted all three gifts and the replayed original to Cashu tokens. Disposable Nutshell redeemed the expected proofs.")


def redeem_recovery(socket_path):
    payload = json.load(sys.stdin)
    transport = httpx.HTTPTransport(uds=socket_path)
    with httpx.Client(transport=transport, base_url="http://mint", timeout=5) as mint:
        current = expect(mint.get("/v1/keys"))["keysets"][0]
        recipient = PrivateKey(bytes.fromhex(payload["recipient"]))
        wrong = PrivateKey(bytes.fromhex(payload["wrong"]))
        redeem(mint, current["id"], current["keys"], payload["proofs"], recipient, [wrong], payload["net"])


if __name__ == "__main__":
    if sys.argv[1] == "--redeem":
        redeem_recovery(sys.argv[2])
    else:
        run(*map(Path, sys.argv[1:]))
