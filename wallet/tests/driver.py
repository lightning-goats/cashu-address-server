from contextlib import ExitStack
from pathlib import Path
import os
import json
from hashlib import sha256
import sqlite3
import subprocess
import sys
import time
from unittest.mock import patch
from coincurve import PrivateKey

from attended_cas import start_cas, wait_for
from attended_mint import fixture, stop_process
from mint_acceptance import invoice

root, support, binary, inbox = map(Path, sys.argv[1:])
pg = Path(os.environ.get("CAS_TEST_PG_BIN", "/usr/lib/postgresql/18/bin"))
melt_fault = os.environ.get("CAS_WALLET_TEST_MELT_FAULT")
expiry_test = os.environ.get("CAS_WALLET_TEST_EXPIRY") == "yes"
delivery_fence = os.environ.get("CAS_WALLET_TEST_DELIVERY_FENCE") == "yes"
assert not delivery_fence or os.environ.get("CAS_WALLET_TEST_AUTOMATIC") == "yes"
direct = os.environ.get("CAS_WALLET_TEST_DIRECT") == "yes"
real_direct = os.environ.get("CAS_WALLET_TEST_DIRECT_REAL") == "yes"
real_auto = os.environ.get("CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL") == "yes"
assert not (real_direct and real_auto)
assert not real_direct or (direct and os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes")
assert not real_auto or (os.environ.get("CAS_WALLET_TEST_AUTOMATIC_INBOX") == "yes"
                         and os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes")
canonical = real_direct or real_auto
cas_origin = "https://lightning-goats.com" if canonical else "https://addresses.example.com"
wallet_origin = "https://wallet.lightning-goats.com" if canonical else "https://wallet.fixture.test"
production_assets = bool(os.environ.get("CAS_WALLET_TEST_RELEASE_DIST"))
mint_origin = "https://mint.lightning-goats.com" if production_assets else "https://mint.example.com"
receive_relay = "wss://nos.lol/" if production_assets else "wss://relay.example.com"
runtime = Path(os.environ["CAS_WALLET_TEST_ISSUER_RUNTIME"]) if melt_fault or direct or delivery_fence or real_auto else None

def verify_delivery_fence(sql, boundary, root, adapter, executable, mint, owner):
    assert sql(f"""SELECT count(*) FROM personal_payment
                   WHERE delivery_admitted_at >= to_timestamp({boundary})""") == "1"
    sql(f"""
        BEGIN;
        INSERT INTO account(pubkey) VALUES (decode(repeat('42',32),'hex'));
        INSERT INTO wallet_route(owner,domain,version,key_id,nonce,encrypted_request)
          SELECT decode(repeat('42',32),'hex'),domain,route_version,'fixture',journal_nonce,encrypted_capsule
          FROM personal_payment;
        INSERT INTO address(domain,name,owner,kind)
          SELECT domain,'different',owner,'alias' FROM personal_payment;
        INSERT INTO address(domain,name,owner,kind)
          SELECT domain,'unrelated',decode(repeat('42',32),'hex'),'alias' FROM personal_payment;

        INSERT INTO personal_payment(operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,
          redemption_fee,description_hash,zap_event,journal_key_id,journal_nonce,encrypted_capsule,
          journal_digest,journal_confirmed_at,quote_id,invoice,payment_hash,invoice_expires_at,
          paid_at,created_at,delivery_admitted_at)
        SELECT ('00000000-0000-4000-8000-' || lpad(n::text,12,'0'))::uuid, domain,
          CASE n WHEN 5 THEN 'different' WHEN 6 THEN 'unrelated' ELSE name END,
          CASE WHEN n=6 THEN decode(repeat('42',32),'hex') ELSE owner END,
          route_version,mint,amount_msat,keyset_id,redemption_fee,description_hash,
          CASE WHEN n=7 THEN decode(repeat('ab',32),'hex') END,
          journal_key_id,journal_nonce,encrypted_capsule,journal_digest,journal_confirmed_at,
          'fixture-parked-' || n,invoice,decode(lpad(n::text,64,'0'),'hex'),invoice_expires_at,
          clock_timestamp(),
          CASE WHEN n<4 THEN to_timestamp({boundary}-100) ELSE clock_timestamp() END,
          CASE WHEN n IN (1,4) THEN NULL WHEN n<4 THEN to_timestamp({boundary}-1)
               ELSE to_timestamp({boundary}) END
        FROM personal_payment CROSS JOIN generate_series(1,7) n;

        INSERT INTO personal_issuance(operation,key_id,nonce,encrypted_proofs)
        SELECT p.operation,i.key_id,i.nonce,i.encrypted_proofs FROM personal_payment p
        CROSS JOIN personal_issuance i WHERE p.quote_id LIKE 'fixture-parked-%';
        INSERT INTO personal_payment_job(operation,kind,next_attempt_at)
        SELECT operation,'private_delivery',clock_timestamp()-interval '1 day'
        FROM personal_payment WHERE quote_id LIKE 'fixture-parked-%';
        INSERT INTO personal_publication_input(operation,kind,nonce,ciphertext)
        SELECT p.operation,i.kind,i.nonce,i.ciphertext FROM personal_payment p
        CROSS JOIN personal_publication_input i WHERE p.quote_id LIKE 'fixture-parked-%'
        AND i.kind='private_delivery';
        INSERT INTO personal_delivery_observation(operation,refresh_after,next_observation_at)
        SELECT operation,
          CASE WHEN quote_id IN ('fixture-parked-3','fixture-parked-4')
               THEN clock_timestamp()-interval '1 day' ELSE clock_timestamp()+interval '1 day' END,
          clock_timestamp()-interval '1 day'
        FROM personal_payment WHERE quote_id LIKE 'fixture-parked-%';
        UPDATE personal_delivery_observation SET next_observation_at=clock_timestamp()-interval '1 second'
        WHERE operation IN (SELECT operation FROM personal_payment WHERE quote_id NOT LIKE 'fixture-parked-%');
        COMMIT;
    """)
    parked = """SELECT md5(string_agg(row_to_json(j)::text || row_to_json(s)::text, '' ORDER BY p.operation))
                FROM personal_payment p JOIN personal_payment_job j USING(operation)
                JOIN personal_delivery_observation s USING(operation)
                WHERE p.quote_id LIKE 'fixture-parked-%'"""
    saved = sql(parked)
    subprocess.run([executable], env={**os.environ,
        "CAS_DB_USER":"cas_delivery", "CAS_DB_SOCKET":str(adapter.root),
        "CAS_ORIGIN":"https://addresses.example.com", "CAS_FIXTURE_MINT_HTTP":mint["wallet_upstream"],
        "CAS_FIXTURE_CAPTURE_DELIVERY":str(root/"fenced-gift.json"),
        "CREDENTIALS_DIRECTORY":str(adapter.root/"inbox-credentials"),
        "CAS_FIXED_FREE_OWNER":owner, "CAS_FIXED_FREE_ALIAS":"recipient",
        "CAS_DELIVERY_NEW_SINCE_UNIX":str(boundary)}, check=True, timeout=25)
    assert sql(parked) == saved
    assert sql("""SELECT count(*) FROM personal_publication p JOIN personal_payment q USING(operation)
                  WHERE p.kind='private_delivery' AND q.quote_id NOT LIKE 'fixture-parked-%'""") == "1"
    assert sql("""SELECT count(*) FROM personal_publication p JOIN personal_payment q USING(operation)
                  WHERE p.kind='private_delivery' AND q.quote_id LIKE 'fixture-parked-%'""") == "0"
    (root/"fenced-gift-ready").touch(exist_ok=False)
    print("Four historical rows and three scope controls unchanged. One fresh payment observed and published by the delivery role.",flush=True)


with ExitStack() as stack:
    if expiry_test:
        assert melt_fault == "before" and runtime
        stack.enter_context(patch.dict(os.environ, {"MELT_QUOTE_TTL": "15"}))
    adapter, mint = stack.enter_context(fixture(support, binary, 0, issuer_runtime=runtime, wallet_spend=bool(melt_fault)))
    if melt_fault:
        metadata = json.dumps([["text/plain","Disposable browser recipient"]], separators=(",",":"))
        digest = sha256(metadata.encode()).hexdigest()
        adapter.reserve.destination = invoice(8, digest=digest)
        (root / "spend-invoice").write_text(adapter.reserve.destination[0])
        (root / "address-fixture.json").write_text(json.dumps({
            "metadata": metadata,
            "invoice": adapter.reserve.destination[0],
            "wrong_amount": invoice(9, digest=digest)[0],
            "wrong_metadata": invoice(8, digest="cd" * 32)[0],
        }))
    edge = adapter.root / "edge.sock"
    spawn = subprocess.Popen
    edge_env = {}
    fixed_owner = PrivateKey(bytes([27])*32).public_key_xonly.format().hex()

    auto_cutoff = int(time.time()) - 2

    def start_with_fixture_inbox(args, *pos, **kwargs):
        if isinstance(args, list) and args in ([binary, "inbox"], [binary, "serve"]) and real_auto:
            kwargs["env"] = {**kwargs["env"], "CAS_INBOX_AUTOMATIC_ENABLED": "yes",
                "CAS_FIXED_FREE_OWNER": os.environ["CAS_WALLET_TEST_OWNER"],
                "CAS_FIXED_FREE_ALIAS": "recipient",
                "CAS_DELIVERY_NEW_SINCE_UNIX": str(auto_cutoff)}
        if isinstance(args, list) and args == [binary, "inbox"]:
            args = [inbox]
            kwargs["env"] = {**kwargs["env"], "CAS_FIXTURE_MINT_HTTP": mint["wallet_upstream"]}
        if args == [binary, "serve"]:
            if os.environ.get("CAS_WALLET_TEST_SCREENSHOTS"):
                kwargs["env"] = {**kwargs["env"], "CAS_SITE_BRAND": "lightning-goats"}
            if delivery_fence:
                kwargs["env"] = {**kwargs["env"], "CAS_FIXED_FREE_OWNER":fixed_owner,
                                 "CAS_FIXED_FREE_ALIAS":"recipient"}
            if os.environ.get("CAS_WALLET_TEST_RECEIVE") == "yes":
                kwargs["env"] = {**kwargs["env"], "CAS_WALLET_API_ORIGIN": wallet_origin}
            if real_direct:
                edge_env.update(kwargs["env"])
        return spawn(args, *pos, **kwargs)

    with patch("subprocess.Popen", side_effect=start_with_fixture_inbox):
        processes = start_cas(stack, binary, pg, adapter, mint,
                             edge, cas_origin, mint_origin,
                             receive_relay, None, True)
    def sql(query):
        return subprocess.check_output([
            pg/"psql","-XqAt","-v","ON_ERROR_STOP=1","-h",adapter.root,
            "-U","fixture","-d","cashu_address","-c",query,
        ],text=True).strip()

    boundary = int(sql("SELECT floor(extract(epoch FROM clock_timestamp()))")) if delivery_fence else None
    child = subprocess.Popen(["node", Path(__file__).with_name("browser.cjs"), root, edge, mint["wallet_upstream"]])
    stack.callback(stop_process, child)
    processes["browser"] = child
    wait_for((root / "invoice-ready").is_file, processes, "one browser LNURL invoice", 40)
    def snapshot():
        return subprocess.check_output([
            pg / "psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-h", adapter.root,
            "-U", "fixture", "-d", "cashu_address", "-c",
            "SELECT count(*) || ':' || count(p.paid_at) || ':' || count(i.operation) "
            "FROM personal_payment p LEFT JOIN personal_issuance i USING (operation)"
        ], text=True).strip()

    assert snapshot() == "1:0:0"
    assert len(adapter.pending() if hasattr(adapter, "pending") else
               {quote["payment_hash"] for _, quote in adapter.quotes.values()} - adapter.settled_at.keys()) == 1
    adapter.settlement_requests.put_nowait(1)
    wait_for(lambda: snapshot() == "1:1:1", processes, "one CAS-issued paid invoice", 45)
    (root / "issuance-ready").touch(exist_ok=False)
    if delivery_fence:
        wait_for((root/"fence-exported").is_file, processes, "manual export before historical rows were added", 40)
        verify_delivery_fence(sql, boundary, root, adapter, inbox, mint, fixed_owner)
    if melt_fault and not expiry_test:
        wait_for((root / "settle-melt").is_file, processes, "browser observed a durable pending melt", 90)
        assert adapter.reserve.pay_attempts == 1
        adapter.reserve.complete_sends = True
        (root / "melt-ready").touch(exist_ok=False)
    if real_direct:
        wait_for((root / "fixed-direct-requested").is_file, processes, "sender funded before fixed-alias verification", 90)
        fixed_edge = root / "fixed-direct.sock"
        log = stack.enter_context((root / "fixed-direct.log").open("ab"))
        server = spawn([binary, "serve"], env={**edge_env, "CAS_DIRECT_CASHU_ENABLED": "yes",
            "CAS_FIXED_FREE_OWNER": os.environ["CAS_WALLET_TEST_RECIPIENT"],
            "CAS_FIXED_FREE_ALIAS": "recipient",
            "CAS_EDGE_ENDPOINT": str(fixed_edge)}, stdout=log, stderr=log)
        stack.callback(stop_process, server)
        processes["fixed-direct"] = server
        wait_for(fixed_edge.is_socket, processes, "fixed-alias CAS socket", 20)
        (root / "fixed-direct-ready").touch(exist_ok=False)
    assert child.wait(timeout=60) == 0
    assert snapshot() == ("8:8:8" if delivery_fence else "1:1:1")
    assert adapter.reserve.pay_attempts == (1 if melt_fault and not expiry_test else 0)
    if melt_fault and not expiry_test:
        database = adapter.root / "mint/db/mint.sqlite3"
        with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as db:
            db.execute("PRAGMA query_only=ON")
            quote, = db.execute("SELECT quote, amount, fee_paid FROM melt_quotes WHERE state='PAID'").fetchall()
            assert quote[1:] == (8, 1)
            assert db.execute("SELECT sum(amount) FROM proofs_used WHERE melt_quote=?", (quote[0],)).fetchone() == (14,)
            assert db.execute("SELECT count(*) FROM proofs_pending WHERE melt_quote=?", (quote[0],)).fetchone() == (0,)
            assert db.execute("SELECT sum(amount) FROM promises WHERE melt_quote=? AND c_ IS NOT NULL", (quote[0],)).fetchone() == (4,)
        print("Issuer spent 14 sats of original wallet inputs, debited 8 plus 1 Lightning fee, and signed 4 sats change.")
    if expiry_test:
        with sqlite3.connect((adapter.root / "mint/db/mint.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
            assert db.execute("SELECT state, count(*) FROM melt_quotes GROUP BY state").fetchall() == [("UNPAID", 1)]
            assert db.execute("SELECT count(*) FROM proofs_pending").fetchone() == (0,)
        print("Exact issuer retained one unpaid quote with zero pending proofs and zero reserve payment attempts.")
    print("CAS fixture state:", snapshot(), "Synthetic outgoing payments:", adapter.reserve.pay_attempts)
