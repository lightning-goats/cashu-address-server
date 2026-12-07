"""Verify attended fixture routing, explicit settlement, and spendability."""

import hashlib
from pathlib import Path
import ssl
import time
import uuid

from coincurve import PrivateKey
import httpx

from application_mint import PRIVATE
from direct_issuance import redeem, rust
from mint_acceptance import expect


def provider_client(origin, directory, role, *, certificate=None):
    tls = ssl.create_default_context(cafile=directory / f"{role}-ca")
    tls.load_cert_chain(directory / f"{certificate or role}-client")
    token = (directory / f"{role}-token").read_text().strip()
    return httpx.Client(
        base_url=origin, verify=tls, timeout=5, trust_env=False,
        headers={"Authorization": f"Bearer {token}"},
    )


def open_payment(claimant, journal, recipient, gross, keys, invoice_key):
    prepared = rust("prepare", amount=gross, recipient=recipient.public_key.format().hex(), keys=keys)
    operation = str(uuid.uuid4())
    journal_record = {
        "operation": operation, "key_id": "attended-smoke", "nonce": [1] * 12, "ciphertext": [2] * 32,
    }
    assert expect(journal.put(f"{PRIVATE}recovery/{operation}", json=journal_record))["operation"] == operation
    quote_path = f"{PRIVATE}quotes/{operation}"
    claim = rust("sign", plan=prepared["plan"], quote=f"cas-{operation}")
    description = "Attended wallet fixture payment"
    terms = {
        "operation": operation, "amount_sat": gross, "description_hash": hashlib.sha256(description.encode()).hexdigest(),
        "claim_pubkey": prepared["claim_pubkey"], "keyset_id": keys["id"],
        "outputs": claim["outputs"],
    }
    quote = expect(claimant.put(quote_path, json=terms))
    assert quote["quote"] == f"cas-{operation}"
    verified = rust(
        "invoice", invoice=quote["request"], amount_msat=gross * 1000, description=description,
        invoice_key=invoice_key, now=int(time.time()),
    )
    assert verified["payment_hash"] == quote["payment_hash"]
    assert not expect(claimant.get(quote_path))["settled"]
    return quote_path, quote["payment_hash"], claim, prepared


def smoke(adapter, config):
    private = config["CAS_MINT_PRIVATE_ORIGIN"]
    credentials = Path(config["claimant_provider_credentials"])
    balance = adapter.reserve.balance
    with (
        httpx.Client(base_url=config["wallet_upstream"], timeout=5, trust_env=False) as wallet,
        provider_client(private, credentials, "mint") as claimant,
        provider_client(private, credentials, "journal") as journal,
        provider_client(private, credentials, "journal", certificate="mint") as wrong_identity,
    ):
        for path in ("/v1/info", "/v1/keys", "/v1/keysets"):
            expect(wallet.get(path))
        for path in ("/v1/mint/bolt11", "/v1/melt/bolt11", "/fixture/rotate-keyset"):
            assert wallet.post(path, json={}).status_code == 404
        assert wallet.get(PRIVATE + "keysets/active").status_code == 404
        expect(wrong_identity.get(PRIVATE + "recovery/ready"), 403)
        expect(journal.get(PRIVATE + "keysets/active"), 403)
        assert expect(journal.get(PRIVATE + "recovery/ready"))["directory_ready"]
        keyset = expect(claimant.get(PRIVATE + "keysets/active"))
        assert expect(wallet.get(f"/v1/keys/{keyset['id']}"))["keysets"][0]["id"] == keyset["id"]

        recipient = PrivateKey()
        wrong_recipient = PrivateKey()
        gross = 15
        keys = {
            "id": keyset["id"], "denominations": keyset["keys"], "input_fee_ppk": keyset["input_fee_ppk"],
        }
        payments = [
            open_payment(claimant, journal, recipient, gross, keys, config["CAS_INVOICE_KEY"])
            for _ in range(2)
        ]
        assert len({payment_hash for _, payment_hash, _, _ in payments}) == 2
        adapter.settlement_requests.put_nowait(1)
        assert not any(expect(claimant.get(quote_path))["settled"] for quote_path, _, _, _ in payments)
        adapter.settlement_requests.put_nowait(2)
        deadline = time.monotonic() + 10
        for quote_path, _, claim, prepared in payments:
            while not expect(claimant.get(quote_path))["settled"]:
                assert time.monotonic() < deadline
                time.sleep(0.25)
            issued = expect(claimant.put(quote_path + "/issuance", json=claim))
            proofs = rust("recover", keys=keys, plan=prepared["plan"], signatures=issued["signatures"])
            assert sum(item["amount"] for item in proofs) == gross
            redeem(wallet, keyset["id"], keyset["keys"], proofs, recipient, [wrong_recipient], gross - prepared["fee"])
    assert not adapter.errors
    assert adapter.reserve.pay_attempts == 0 and adapter.reserve.balance == balance
    print("Attended fixture separated wallet routes and journal credentials, settled exactly two same-amount invoices, and redeemed each locked payment once.")
