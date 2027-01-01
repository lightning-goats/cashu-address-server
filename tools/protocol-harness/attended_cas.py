"""Run the native payment services against the attended disposable mint."""

import argparse
import base64
from contextlib import ExitStack
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit

import bolt11
from coincurve import PrivateKey
import httpx

from application_mint import PROJECT, disposable_postgres
from attended_mint import fixture, operator_commands, report, stop_process


def unix_client(path):
    return httpx.Client(
        base_url="http://localhost",
        transport=httpx.HTTPTransport(uds=str(path)),
        timeout=3,
        trust_env=False,
    )


def wait_for(check, processes, condition, timeout=35):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        stopped = [name for name, process in processes.items() if process.poll() is not None]
        if stopped:
            raise RuntimeError(f"disposable service exited: {', '.join(stopped)}")
        try:
            if check():
                return
        except (httpx.ConnectError, httpx.TimeoutException):
            pass
        time.sleep(0.2)
    raise RuntimeError(f"timed out waiting for {condition}")


def start_cas(stack, binary, pg_bin, adapter, mint, edge, origin, mint_url, relay, receipt_relay, smoke):
    root = adapter.root
    stack.enter_context(disposable_postgres(root, pg_bin))
    environment = {
        **os.environ,
        "CAS_DB_SOCKET": str(root),
        "CAS_DB_NAME": "cashu_address",
        "CAS_ORIGIN": origin,
        "CAS_MINT_URL": mint_url,
        "CAS_APPROVED_RELAYS": relay,
    }
    if smoke:
        environment["CAS_DB_MAX_CONNECTIONS"] = "1"
    subprocess.run(
        [binary, "migrate"], env={**environment, "CAS_DB_USER": "cas_migrate"}, check=True,
    )
    subprocess.run(
        [pg_bin / "psql", "-X", "-q", "-v", "ON_ERROR_STOP=1", "-h", root,
         "-U", "cas_migrate", "-d", "cashu_address", "-f", PROJECT / "deploy/native/roles.sql"],
        env={**os.environ, "PGOPTIONS": "-c client_min_messages=warning"}, check=True,
    )

    processes = {}

    def start(command, role, directory, credentials, **settings):
        directory.mkdir(exist_ok=True)
        for name, value in credentials.items():
            (directory / name).write_bytes(value)
        log = stack.enter_context((root / f"{command}.log").open("ab"))
        process = subprocess.Popen(
            [binary, command], env={
                **environment, "CAS_DB_USER": f"cas_{role}",
                "CREDENTIALS_DIRECTORY": str(directory), **settings,
            }, stdout=log, stderr=log,
        )
        stack.callback(stop_process, process)
        processes[command] = process

    route = {"route-key": secrets.token_bytes(32)}
    delivery = {"delivery-handoff-key": secrets.token_bytes(32)}
    receipt = {}
    receipt_settings = {}
    if receipt_relay:
        key = PrivateKey()
        receipt = {"receipt-handoff-key": secrets.token_bytes(32)}
        receipt_settings = {
            "CAS_RECEIPT_PUBLIC_KEY": key.public_key_xonly.format().hex(),
            "CAS_RECEIPT_RELAYS": receipt_relay,
        }

    claimant = str(root / "claimant.sock")
    inbox = str(root / "inbox.sock")
    ops = str(root / "ops.sock")
    start("claimant", "claimant", Path(mint["claimant_provider_credentials"]), {
        **route, **delivery, **receipt, "payment-key": secrets.token_bytes(32),
    }, **receipt_settings, CAS_CLAIMANT_ENDPOINT=claimant, CAS_CLAIMANT_OPS_ENDPOINT=ops,
          CAS_MINT_PRIVATE_ORIGIN=mint["CAS_MINT_PRIVATE_ORIGIN"],
          CAS_JOURNAL_ORIGIN=mint["CAS_JOURNAL_ORIGIN"], CAS_INVOICE_KEY=mint["CAS_INVOICE_KEY"],
          CAS_ROUTE_KEY_ID="fixture", CAS_PAYMENT_KEY_ID="fixture", CAS_INVOICE_MAX_AGE_SECS="900",
          CAS_NETWORK="bitcoin", CAS_MIN_MSAT="2000", CAS_MAX_MSAT="50000")

    start("inbox", "inbox", root / "inbox-credentials", delivery, CAS_INBOX_ENDPOINT=inbox)
    start("serve", "web", root / "web-credentials", route, CAS_EDGE_ENDPOINT=str(edge),
          CAS_CLAIMANT_UPSTREAM=claimant, CAS_INBOX_UPSTREAM=inbox, CAS_ROUTE_KEY_ID="fixture",
          CAS_ENROLLMENT_ENABLED="yes", CAS_PUBLIC_PAGES_ENABLED="yes")
    if not smoke:
        start("deliver", "delivery", root / "delivery-credentials", {
            **delivery, "delivery-signing-key": PrivateKey().secret.hex().encode(),
        })
    if receipt_relay:
        start("sign-receipts", "signer", root / "receipt-credentials", {
            **receipt, "receipt-signing-key": key.secret.hex().encode(),
        }, **receipt_settings)

    with unix_client(ops) as client:
        wait_for(lambda: client.get("/ready").is_success, processes, "claimant readiness")
    with unix_client(edge) as client:
        wait_for(lambda: client.get("/healthz").status_code == 204, processes, "edge readiness")
    wait_for(lambda: Path(inbox).is_socket(), processes, "inbox socket")
    return processes


def signed_post(client, key, challenge, data, challenge_data=None, *, expected_error=None, no_content=False):
    response = client.post(challenge, json=challenge_data)
    assert response.is_success, "challenge rejected"
    url = response.json()["sign_url"]
    path = urlsplit(url)
    body = json.dumps(data, separators=(",", ":")).encode()
    public = key.public_key_xonly.format().hex()
    timestamp = int(time.time())
    tags = [["u", url], ["method", "POST"], ["payload", sha256(body).hexdigest()]]
    fields = [0, public, timestamp, 27235, tags, ""]
    digest = sha256(json.dumps(fields, separators=(",", ":")).encode()).digest()
    event = dict(id=digest.hex(), pubkey=public, created_at=timestamp, kind=27235, tags=tags,
                 content="", sig=key.sign_schnorr(digest).hex())
    authorization = base64.b64encode(json.dumps(event).encode()).decode()
    response = client.post(f"{path.path}?{path.query}", content=body, headers={
        "Authorization": f"Nostr {authorization}", "Content-Type": "application/json",
    })
    if expected_error:
        assert response.status_code == expected_error, f"unexpected status ({response.status_code})"
        assert "token" not in response.json()
        return None
    assert response.is_success, f"signed POST rejected ({response.status_code})"
    if no_content:
        assert response.status_code == 204 and not response.content
        return None
    return response.json()


def rehearse(edge, adapter, processes):
    owner = PrivateKey()
    locked = (PROJECT / "tests/fixtures/android-locked.txt").read_text().strip()
    with unix_client(edge) as client:
        account = signed_post(client, owner, "/api/v1/account/challenge", {
            "wallet_request": locked, "expected_version": 0, "disclose_direct_request": False,
            "profile": {"visible": True, "publish_nip05": False, "display_name": "Fixture recipient",
                        "about": "", "website": ""},
        })
        name, _, domain = account["address"].partition("@")
        assert name and domain == "addresses.example.com" and account["route_version"] == 1
        profile = client.get(f"/api/v1/address/{name}")
        assert profile.is_success and profile.json()["display_name"] == "Fixture recipient", (
            "signed public profile did not resolve"
        )
        discovery = client.get(f"/.well-known/lnurlp/{name}").json()
        callback = urlsplit(discovery["callback"])
        assert discovery["tag"] == "payRequest" and callback.hostname == domain
        hashes = set()
        for _ in range(2):
            invoice = bolt11.decode(client.get(callback.path, params={"amount": 15000}).json()["pr"])
            assert invoice.amount_msat == 15000
            hashes.add(invoice.payment_hash)
        assert len(hashes) == 2

        def inbox():
            return signed_post(client, owner, "/api/v1/inbox/challenge", {}, {"action": "list"})["payments"]

        awaiting = inbox()
        assert len(awaiting) == 2
        assert all(item["amount_msat"] == 15000 and not item["paid"] and not item["issued"] for item in awaiting)
        operations = {item["operation"] for item in awaiting}
        adapter.settlement_requests.put_nowait(2)

        def issued():
            payments = inbox()
            assert {item["operation"] for item in payments} == operations
            return all(item["paid"] and item["issued"] for item in payments)

        wait_for(issued, processes, "two settled and issued payments", timeout=60)
    report(signed_enrollment=True, distinct_fixture_invoices=2, issued_inbox_payments=2, amount_msat=15000)


def check_pool_ceilings(binary, pg_bin, root):
    for invalid in ("", "0", "9", "bad"):
        result = subprocess.run(
            [binary, "report"], env={**os.environ, "CAS_DB_MAX_CONNECTIONS": invalid},
            capture_output=True, text=True, check=False,
        )
        assert result.returncode == 1 and "CAS_DB_MAX_CONNECTIONS" in result.stderr, (
            "invalid connection limit accepted"
        )
    rows = subprocess.check_output(
        [pg_bin / "psql", "-XAt", "-h", root, "-U", "fixture", "-d", "postgres", "-c",
         "SELECT usename, count(*) FROM pg_stat_activity WHERE datname = 'cashu_address' "
         "AND backend_type = 'client backend' GROUP BY usename ORDER BY usename"],
        text=True,
    ).splitlines()
    assert rows == ["cas_claimant|1", "cas_inbox|1", "cas_web|1"], f"unexpected fixture pool counts: {rows}"
    report(per_process_db_ceiling=1, roles_with_one_connection=len(rows))


def endpoint(value, scheme):
    url = urlsplit(value)
    if (url.scheme != scheme or not url.hostname or url.username is not None
            or url.path not in ("", "/") or url.query or url.fragment or any(c.isspace() for c in value)):
        raise argparse.ArgumentTypeError(f"expected a {scheme} origin")
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    support, binary, mode, *arguments = sys.argv[1:]
    smoke = mode == "--attended-cas-smoke"
    parser.add_argument("pg_bin", type=Path)
    parser.add_argument("--origin", type=lambda s: endpoint(s, "https"))
    parser.add_argument("--mint", type=lambda s: endpoint(s, "https"))
    parser.add_argument("--relay", type=lambda s: endpoint(s, "wss"))
    parser.add_argument("--receipt-relay", type=lambda s: endpoint(s, "wss"))
    parser.add_argument("--edge-parent", type=Path)
    parser.add_argument("--wallet-port", type=int, default=0)
    args = parser.parse_args(arguments)
    if not 0 <= args.wallet_port <= 65535:
        parser.error("expected a loopback port from 0 to 65535")
    parent = None
    if smoke:
        if any((args.origin, args.mint, args.relay, args.receipt_relay, args.edge_parent, args.wallet_port)):
            parser.error("the smoke test uses preset origins and private sockets")
        args.origin = "https://addresses.example.com"
        args.mint = "https://mint.example.com"
        args.relay = "wss://relay.example.com"
    else:
        if not all((args.origin, args.mint, args.relay, args.edge_parent)):
            parser.error("provide --origin, --mint, --relay and --edge-parent")
        if args.receipt_relay and urlsplit(args.receipt_relay).hostname == urlsplit(args.relay).hostname:
            parser.error("use a separate approved receipt relay")
        parent = args.edge_parent.resolve(strict=True)
        perms = parent.stat().st_mode
        if not stat.S_ISDIR(perms) or not perms & stat.S_ISGID or perms & 0o027:
            parser.error("the edge parent must be a restricted setgid directory")

    binary = Path(binary)
    pg_bin = args.pg_bin.resolve(strict=True)
    with ExitStack() as stack:
        adapter, mint = stack.enter_context(fixture(Path(support), binary, args.wallet_port))
        edge_dir = adapter.root
        if parent is not None:
            edge_dir = Path(stack.enter_context(TemporaryDirectory(prefix="cas-stage-", dir=parent)))
            edge_dir.chmod(0o2750)
        edge = edge_dir / "edge.sock"
        processes = start_cas(
            stack, binary, pg_bin, adapter, mint,
            edge, args.origin, args.mint, args.relay, args.receipt_relay, smoke,
        )
        if smoke:
            rehearse(edge, adapter, processes)
            check_pool_ceilings(binary, pg_bin, adapter.root)
        else:
            report(cas_edge_socket=str(edge), wallet_upstream=mint["wallet_upstream"],
                   receipt_signer=bool(args.receipt_relay), settlement="simulated")
            operator_commands(adapter)


if __name__ == "__main__":
    main()
