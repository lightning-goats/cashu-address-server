"""Pay fixture invoices, restore blinded promises, decrypt gifts and redeem."""
import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time
from uuid import uuid4

from coincurve import PrivateKey, PublicKey
from cashu.core.base import BlindedMessage
from cashu.core.crypto import b_dhke
from cashu.core.nuts import nut18
from mnemonic import Mnemonic

from mint_acceptance import (
    Fixture, PROJECT_TOKEN, TEST_SIGNER, encode_outputs, expect, new_outputs, proof, start_mint, wallet_state,
)

FIXTURE_MINT = "https://mint.example.com"
REQUEST_ID = "reusable-fixture"
QUOTE_PATH = "/private/v1/project-quotes"
REDEEM_PATH = "/v1/swap"
FACE = 15
FEE_PPK = 100
NET = 14
DAY = 24 * 60 * 60


def wrap(support, payload, transport, timestamp=None):
    command = ["node"]
    environment = os.environ.copy()
    if timestamp is not None:
        command += ["--require", str(Path(__file__).resolve().with_name("virtual-clock.cjs"))]
        environment["CAS_FIXTURE_EPOCH_SECONDS"] = str(timestamp)
    return json.loads(subprocess.run(
        [*command, "operator_wrap.cjs"], cwd=support, env=environment, capture_output=True, text=True, check=True,
        input=json.dumps({"recipient": transport.public_key_xonly.format().hex(), "payload": payload}),
    ).stdout)


def unpack(support, payload, transport, wrong_transport, envelope=None):
    if envelope is None:
        envelope = wrap(support, payload, transport)
    serialized = json.dumps(envelope)
    program = """
const fs = require('node:fs');
const sdk = require('./operator_wrap.cjs').sdk();
try {
    const {key, event} = JSON.parse(fs.readFileSync(0, 'utf8'));
    if (event.kind !== 1059 || !sdk.verifyEvent(event)) process.exit(2);
    const rumor = sdk.nip59.unwrapEvent(event, Uint8Array.from(Buffer.from(key, 'hex')));
    if (rumor.kind !== 14) process.exit(2);
    process.stdout.write(rumor.content);
} catch { process.exit(3); }
"""
    def decrypt(key):
        return subprocess.run(
            ["node", "-e", program], cwd=support, capture_output=True, text=True,
            input=json.dumps({"key": key.secret.hex(), "event": envelope}),
        )
    assert decrypt(wrong_transport).returncode == 3
    result = decrypt(transport)
    result.check_returncode()
    decoded = json.loads(result.stdout)
    assert decoded == payload
    assert all(item["secret"] not in serialized for item in decoded["proofs"])
    return decoded["proofs"]


def recover_after_eviction(support, payload, transport, wrong_transport):
    returning = int(time.time())
    first = wrap(support, payload, transport, returning - 8 * DAY)
    receiver = transport.public_key_xonly.format().hex()
    retained = {first["id"]: first}

    def visible(since):
        return [event for event in retained.values()
                if event["kind"] == 1059 and ["p", receiver] in event["tags"] and event["created_at"] >= since]

    assert visible(returning - 11 * DAY) == [first]  # Accepted while the recipient was away.
    assert visible(returning - 7 * DAY) == []  # Even retained history is now outside the wallet window.
    del retained[first["id"]]
    assert visible(returning - 11 * DAY) == []
    fresh = wrap(support, payload, transport, returning)
    duplicate = wrap(support, payload, transport, returning)
    assert len({first["id"], fresh["id"], duplicate["id"]}) == 3
    for event in (fresh, fresh, duplicate):  # Same-event retry and independent fresh wrap.
        retained[event["id"]] = event
    found = visible(returning - 7 * DAY)
    assert found == [fresh, duplicate]
    return tuple(unpack(support, payload, transport, wrong_transport, event) for event in found)


def rust(command, *, succeeds=True, **fields):
    result = subprocess.run(
        [os.environ.get("CAS_TEST_ISSUANCE_FIXTURE", sys.argv[2])], capture_output=True, text=True,
        input=json.dumps({"command": command, **fields}),
    )
    if not succeeds:
        assert result.returncode != 0
        return
    assert result.returncode == 0, f"Rust fixture command failed: {command}"
    return json.loads(result.stdout)


def confirmed_proofs(mint, reserve, root, recipient, transport, wrong_transport, keyset, keys, support, *, offline):
    recipient_key = recipient.public_key.format().hex()
    fixture_keys = {"id": keyset, "denominations": keys, "input_fee_ppk": FEE_PPK}
    frozen = rust("prepare", amount=FACE, recipient=recipient_key, keys=fixture_keys)
    assert frozen["fee"] == FACE - NET
    description = "fixture address metadata"
    request = {
        "request_id": str(uuid4()), "amount_sat": FACE,
        "description_hash": hashlib.sha256(description.encode()).hexdigest(),
        "claim_pubkey": frozen["claim_pubkey"],
    }
    frozen_file = root / request["request_id"]
    frozen_file.write_text(json.dumps(frozen["plan"]))
    headers = {"Authorization": "Bearer " + PROJECT_TOKEN}
    expect(mint.post(QUOTE_PATH, json=request), 401)
    quote = expect(mint.post(QUOTE_PATH, json=request, headers=headers))
    assert quote["quote"] == "goats-" + request["request_id"]
    assert quote["pubkey"] == request["claim_pubkey"]
    assert expect(mint.post(QUOTE_PATH, json=request, headers=headers))["request"] == quote["request"]
    terms = {
        "invoice": quote["request"], "amount_msat": FACE * 1000, "description": description,
        "invoice_key": PrivateKey(bytes.fromhex(TEST_SIGNER)).public_key.format().hex(),
        "now": int(time.time()),
    }
    invoice = rust("invoice", **terms)
    for bad_terms in [
        {"description": "wrong metadata"}, {"amount_msat": FACE * 1000 + 1},
        {"invoice_key": recipient_key}, {"now": invoice["expiry"]},
    ]:
        rust("invoice", succeeds=False, **{**terms, **bad_terms})

    restored = json.loads(frozen_file.read_text())
    claim = {"quote": quote["quote"], **rust("sign", quote=quote["quote"], plan=restored)}
    expect(mint.post("/v1/mint/bolt11", json=claim), 400)
    reserve.paid.add(invoice["payment_hash"])
    for _ in range(30):
        status = expect(mint.get(f"/v1/mint/quote/bolt11/{quote['quote']}"))
        if status["state"].upper() == "PAID":
            break
        time.sleep(.1)
    else:
        raise AssertionError("fixture quote did not settle")

    # Treat a successful HTTP response as lost, then ask only about frozen outputs.
    assert mint.post("/v1/mint/bolt11", json=claim).status_code == 200
    promises = expect(mint.post("/v1/restore", json={"outputs": claim["outputs"]}))
    assert [item["B_"] for item in promises["outputs"]] == [item["B_"] for item in claim["outputs"]]
    signatures = promises["signatures"]
    locked = rust("recover", plan=restored, keys=fixture_keys, signatures=signatures)
    rust("recover", succeeds=False, plan=restored, keys=fixture_keys, signatures=signatures[:-1])
    rust("recover", succeeds=False, plan=restored, keys=fixture_keys, signatures=signatures[::-1])
    tampered = [item.copy() for item in signatures]
    tampered[0]["dleq"] = signatures[1]["dleq"]
    rust("recover", succeeds=False, plan=restored, keys=fixture_keys, signatures=tampered)
    for proof in locked:
        kind, fields = json.loads(proof["secret"])
        assert kind == "P2PK" and set(fields) == {"nonce", "data"} and fields["data"] == recipient_key
        assert wallet_state(mint, proof) == "UNSPENT"
    ids = rust("proof_state_ids", proofs=locked)
    observed = expect(mint.post("/v1/checkstate", json={"Ys": ids}))["states"]
    assert [item["Y"] for item in observed] == ids
    assert all(item["state"] == "UNSPENT" for item in observed)
    assert sum(item["amount"] for item in locked) == FACE
    payload = {"id": REQUEST_ID, "mint": FIXTURE_MINT, "unit": "sat", "proofs": locked}
    if offline:
        proofs, replayed = recover_after_eviction(support, payload, transport, wrong_transport)
    else:
        proofs = unpack(support, payload, transport, wrong_transport)
        replayed = proofs
    return invoice["payment_hash"], proofs, replayed


def recover_portable_file(root, proofs):
    project = Path(__file__).resolve().parents[2]
    module_url = (project / "web/recovery-file.mjs").as_uri()
    container = root / "payment.casecash"
    recovered = root / "payment.cashu"
    payload = {"token": [{"mint": FIXTURE_MINT, "proofs": proofs}], "unit": "sat"}
    token = "cashuA" + base64.urlsafe_b64encode(json.dumps(payload).encode()).decode()
    encrypt = """
        import fs from "node:fs";
        const {encryptToken} = await import(process.argv[1]);
        const {file, code} = await encryptToken(fs.readFileSync(0, "utf8"));
        fs.writeFileSync(process.argv[2], file, {flag: "wx", mode: 0o600});
        process.stdout.write(code);
    """
    key = subprocess.run(
        ["node", "--input-type=module", "-e", encrypt, module_url, container],
        input=token, capture_output=True, text=True, check=True, timeout=10,
    ).stdout
    subprocess.run(
        ["node", project / "tools/recovery/open-export.mjs", container, recovered],
        input=key + "\n", capture_output=True, text=True, check=True, timeout=10,
    )
    restored = recovered.read_text()
    assert restored == token
    return json.loads(base64.urlsafe_b64decode(restored.removeprefix("cashuA")))["token"][0]["proofs"]


def redeem(mint, keyset, keys, proofs, recipient, wrong_recipients, net, replayed=None):
    def inputs(key, selected):
        return [
            {**item, "witness": json.dumps({
                "signatures": [key.sign_schnorr(hashlib.sha256(item["secret"].encode()).digest()).hex()],
            })}
            for item in selected
        ]

    amounts = [1 << bit for bit in range(net.bit_length()) if net & (1 << bit)]
    outputs, material = new_outputs(keyset, amounts)
    request = {"outputs": encode_outputs(outputs)}
    for wrong_recipient in wrong_recipients:
        expect(mint.post(REDEEM_PATH, json={**request, "inputs": inputs(wrong_recipient, proofs)}), 400)
        assert all(wallet_state(mint, item) == "UNSPENT" for item in proofs)
    result = expect(mint.post(REDEEM_PATH, json={**request, "inputs": inputs(recipient, proofs)}))
    assert sum(item["amount"] for item in result["signatures"]) == net
    assert all(wallet_state(mint, item) == "SPENT" for item in proofs)
    ids = rust("proof_state_ids", proofs=proofs)
    observed = expect(mint.post("/v1/checkstate", json={"Ys": ids}))["states"]
    assert [item["Y"] for item in observed] == ids
    assert all(item["state"] == "SPENT" for item in observed)
    fresh, _ = new_outputs(keyset, amounts)
    previously_delivered = proofs if replayed is None else replayed
    expect(mint.post(REDEEM_PATH, json={"inputs": inputs(recipient, previously_delivered), "outputs": encode_outputs(fresh)}), 400)
    return [proof(signature, secret, keys)
            for signature, secret in zip(result["signatures"], material, strict=True)]


def pay_direct(mint, reserve, keyset, keys, funds, support):
    # These keys belong to the checked-in synthetic Android builder fixture.
    recipient = PrivateKey.from_int(1)
    transport = PrivateKey.from_int(2)
    original = Path(sys.argv[3]).read_text().strip()
    published = rust("direct_request", request=original, mint=FIXTURE_MINT, relay="wss://relay.example.com")
    request = nut18.deserialize(published)
    assert request.m == [FIXTURE_MINT + "/"] and request.u == "sat"
    assert request.a is None and not request.s and request.i == "synthetic-wallet"
    assert request.t == nut18.deserialize(original).t
    assert request.nut10.k == "P2PK" and request.nut10.t is None
    assert request.nut10.d == recipient.public_key.format().hex()

    # Spend existing same-mint wallet funds. The sender constructs its own locked outputs.
    receives_before = reserve.receives.copy()
    assert sum(item["amount"] for item in funds) == 14
    outputs, material = [], []
    for amount in (1, 4, 8):
        secret = json.dumps(["P2PK", {"nonce": secrets.token_hex(32), "data": request.nut10.d}])
        blinded, factor = b_dhke.step1_alice(secret)
        outputs.append(BlindedMessage(id=keyset, amount=amount, B_=blinded.format().hex()))
        material.append((secret, factor))
    signatures = expect(mint.post(REDEEM_PATH, json={"inputs": funds, "outputs": encode_outputs(outputs)}))["signatures"]
    locked = [
        {**proof(signature, output, keys), "dleq": {**signature["dleq"], "r": output[1].to_hex()}}
        for signature, output in zip(signatures, material, strict=True)
    ]
    assert sum(item["amount"] for item in locked) == 13
    assert all(wallet_state(mint, item) == "SPENT" for item in funds)
    payload = {"id": request.i, "mint": request.m[0], "unit": request.u, "proofs": locked}
    received = unpack(support, payload, transport, PrivateKey())
    for item in received:
        dleq = item["dleq"]
        assert b_dhke.carol_verify_dleq(
            item["secret"], PrivateKey.from_hex(dleq["r"]), PublicKey(bytes.fromhex(item["C"])),
            PrivateKey.from_hex(dleq["e"]), PrivateKey.from_hex(dleq["s"]),
            PublicKey(bytes.fromhex(keys[str(item["amount"])])),
        )
    redeem(mint, keyset, keys, received, recipient, [PrivateKey()], 12)
    assert reserve.receives == receives_before and reserve.pay_attempts == 0


def run(support):
    with TemporaryDirectory(prefix="cas-issuance-") as raw:
        root = Path(raw)
        (root / "mint-seed").write_text(Mnemonic("english").generate(strength=128))
        (root / "project-quote-token").write_text(PROJECT_TOKEN)
        with Fixture(root / "reserve.sock") as reserve:
            worker = threading.Thread(target=reserve.serve_forever, daemon=True)
            worker.start()
            process, mint = start_mint(
                root, root / "mint.sock", root / "reserve.sock", root, input_fee_ppk=FEE_PPK,
            )
            try:
                current = expect(mint.get("/v1/keys"))["keysets"][0]
                keyset, keys = current["id"], current["keys"]
                alice, bob = PrivateKey(), PrivateKey()
                alice_transport, bob_transport = PrivateKey(), PrivateKey()
                hashes = set()
                wallet_funds = []
                for index, (recipient, wrong, transport, other_transport) in enumerate([
                    (alice, bob, alice_transport, bob_transport),
                    (bob, alice, bob_transport, alice_transport),
                    (alice, bob, alice_transport, bob_transport),
                ]):
                    payment_hash, proofs, replayed = confirmed_proofs(
                        mint, reserve, root, recipient, transport, other_transport, keyset, keys, support, offline=index == 0,
                    )
                    hashes.add(payment_hash)
                    if index == 0:
                        proofs = recover_portable_file(root, proofs)
                    wallet_funds.append(redeem(mint, keyset, keys, proofs, recipient, [wrong], NET, replayed))
                assert len(hashes) == 3
                assert reserve.pay_attempts == 0
                pay_direct(mint, reserve, keyset, keys, wallet_funds[-1], support)
                if os.environ.get("CAS_TEST_NDK_NUTZAP") == "yes":
                    receives_before = reserve.receives.copy()
                    subprocess.run(
                        ["bun", "nutzap.mjs"], cwd=Path(__file__).resolve().parent / "ndk",
                        check=True, text=True, timeout=30,
                        input=json.dumps({"socket": str(root / "mint.sock"), "funds": wallet_funds[0]}),
                    )
                    assert all(wallet_state(mint, item) == "SPENT" for item in wallet_funds[0])
                    assert reserve.receives == receives_before and reserve.pay_attempts == 0
            finally:
                mint.close()
                process.terminate()
                process.wait(timeout=10)
                reserve.shutdown()
                worker.join(timeout=10)
    print("3 distinct 15-sat quotes; original proofs restored; 3 gifts decrypted by their recipients; 14 sat redeemed per quote.")
    print("After eight simulated offline days and relay eviction, fresh wraps redeemed the original payment once; the mint rejected the duplicate.")
    print("An encrypted recovery file reopened offline with the original proofs and supplied the first 14-sat redemption.")
    print("Nutshell decoded the published Android request; direct payment locked 13 sats and redeemed 12 sats without a Lightning call.")


if __name__ == "__main__":
    run(Path(sys.argv[1]))
