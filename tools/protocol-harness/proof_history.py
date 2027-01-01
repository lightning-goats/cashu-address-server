"""Private test witness from successful HTTP exchanges, independent of SQL.

Synthetic values only. Do not print or publish the commitments. Ordering of
records in a backup is irrelevant. Multiplicity, keyset, secret identity,
actual signature, mint quote and output order are not.
"""
from hashlib import sha256
import json

from cashu.core.base import Proof


def digest(item):
    return sha256(json.dumps(item, ensure_ascii=True, separators=(",", ":")).encode()).hexdigest()


def spent(item):
    proof = Proof(**{name: item[name] for name in ("id", "amount", "secret", "C")})
    return proof.Y, digest(["spent", proof.id, proof.amount, proof.Y, proof.C])


def promise(quote, index, keyset, amount, blinded, signed):
    assert blinded and signed and amount > 0
    return digest(["promise", quote, index, keyset, amount, blinded, signed])


def observe(history, body, response):
    # Called only for successful /mint/bolt11 or /swap. Independently witness
    # both sides even when the test subsequently drops the HTTP response.
    inputs = body.get("inputs", [])
    assert bool(inputs) != bool(body.get("quote"))
    history["spent"].extend(spent(item)[1] for item in inputs)
    outputs = zip(body["outputs"], response["signatures"], strict=True)
    for index, (output, signature) in enumerate(outputs):
        assert (output["id"], output["amount"]) == (signature["id"], signature["amount"])
        history["promises"].append(promise(body.get("quote"), index, output["id"],
                                           output["amount"], output["B_"], signature["C_"]))


def compare(db, history):
    seen = []
    for keyset, amount, y, secret, signature, melt in db.execute(
            "SELECT id,amount,y,secret,c,melt_quote FROM proofs_used"):
        expected_y, entry = spent(dict(id=keyset, amount=amount, secret=secret, C=signature))
        assert y == expected_y and melt is None
        seen.append(entry)
    assert sorted(seen) == sorted(history["spent"]), "spent membership"
    signed = []
    for quote, index, keyset, amount, blinded, signature, melt in db.execute(
            "SELECT mint_quote,order_index,id,amount,b_,c_,melt_quote FROM promises"):
        assert melt is None
        signed.append(promise(quote, index, keyset, amount, blinded, signature))
    assert sorted(signed) == sorted(history["promises"]), "promise membership"
