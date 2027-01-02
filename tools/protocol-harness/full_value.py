"""Observe ordinary Send after completion and revocation of the one-sat MCP trial."""
from copy import deepcopy
import json

import paired_guest as paired
import proof_history
from mint_acceptance import wallet_state


# Re-spend one sat from the 100-sat credit before returning it in full.
# The guest's newly claimed input denominations cannot represent 1 exactly.
LEGS = ((1, 0), (1, 1), (21, 0), (21, 1), (100, 0), (1, 1), (1, 0), (100, 1))


class Transfers:
    # Each leg consumes one sender swap and one recipient swap. This
    # observer never chooses inputs, creates proofs or performs a retry.
    plan = [(sats, owner ^ receiving, bool(receiving))
            for sats, owner in LEGS for receiving in (0, 1)]

    def __init__(self, trial, db, history, batches):
        assert len(batches) == 10
        self.adapter = trial.adapter
        self.db, self.history = db, history
        self.initial = deepcopy(paired.save_state(self.adapter))
        self.held = batches[-2:]  # Keep the guest receipt and the zap out of Direct.
        self.step = 0
        self.spent = 8 * 15 + 4  # eight automatic credits and the MCP round trip
        self.change = 0
        self.balances = [120, 0]
        self.proofs = {}
        self.restored = False
        self.check()

    def check(self):
        assert paired.save_state(self.adapter) == self.initial
        paired.reconcile(self.db, *self.initial, self.history, spent=self.spent, receipts=10)
        for batch in self.held:
            assert all(wallet_state(self.adapter.mint, item) == "UNSPENT" for item in batch)

    def exchange(self, index, path, body):
        sats, owner, receiving = self.plan[self.step]
        assert owner == index and not self.restored
        mint = self.adapter.mint
        if path == "/v1/swap":
            assert not self.proofs
            amount = sum(p["amount"] for p in body["inputs"])
            assert amount == sum(output["amount"] for output in body["outputs"])
            if receiving:
                assert amount == sats
                assert all(json.loads(p["secret"])[0] == "P2PK" for p in body["inputs"])
            else:
                assert sats <= amount <= self.balances[owner]
                if owner and self.balances[owner] == 100 and sats == 1:
                    assert amount > sats
                if owner and sats == 100:
                    assert amount == self.balances[owner] == 100 and self.change > 0
                self.change += amount - sats
            assert all(wallet_state(mint, item) == "UNSPENT" for item in body["inputs"])
            start = len(self.history["promises"])
            result = mint.post(path, json=body)
            assert result.is_success
            signed = self.history["promises"][start:]
            for pos, (out, fingerprint) in enumerate(zip(body["outputs"], signed, strict=True)):
                assert out["B_"] not in self.proofs
                self.proofs[out["B_"]] = (pos, out["amount"], out["id"], fingerprint)
            assert self.proofs and all(wallet_state(mint, item) == "SPENT" for item in body["inputs"])
            self.spent += amount
        else:
            assert path == "/v1/restore" and self.proofs
            result = mint.post(path, json=body)
            assert result.is_success
            reply = result.json()
            for request, output, sig in zip(body["outputs"], reply["outputs"], reply["signatures"], strict=True):
                assert all(request[k] == output[k] for k in ("id", "amount", "B_"))
                pos, amount, keyset, expected = self.proofs.pop(output["B_"])
                assert output["amount"] == sig["amount"] == amount
                assert output["id"] == sig["id"] == keyset
                assert proof_history.promise(None, pos, keyset, amount, output["B_"], sig["C_"]) == expected
            assert not self.proofs
            self.restored = True
        self.check()
        return result.json()

    def confirm(self, step):
        assert self.restored and step == self.step + 1
        self.check()
        amount, owner, receiving = self.plan[self.step]
        self.balances[owner] += amount if receiving else -amount
        assert min(self.balances) >= 0
        assert sum(self.balances) == (120 if receiving else 120 - amount)
        self.step = step
        self.restored = False
        return True

    def finish(self):
        assert self.step == len(self.plan) and not self.proofs and not self.restored
        assert self.balances == [120, 0] and self.change > 0
        assert self.spent == 124 + 2 * sum(amount for amount, _ in LEGS) + self.change
        self.check()
        print("PASS 16 committed Direct swaps and exactly 16 original restorations,"
              " unchanged funding, untouched manual receipt and zap, change", self.change)
        return self.spent
