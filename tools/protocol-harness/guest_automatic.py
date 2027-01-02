"""Opt-in guest HTTPS, migration and restore checks. Disposable identities only."""
from contextlib import ExitStack
import os
from pathlib import Path
import socket
import sys

from coincurve import PrivateKey

import packaged_guest as pg

PREFIX = "/api/v1/inbox/automatic/"
CUTOFF = "CAS_GUEST_AUTOMATIC_SINCE_UNIX"


def session(client, owner, error=None):
    result = pg.signed_post(client, owner, PREFIX+"challenge", {}, expected_error=error)
    if not error:
        assert set(result) == {"token", "expires_in"} and result["expires_in"] == 600
        assert len(result["token"]) == 43
        return result["token"]


def call(client, token, route, body, expected=200):
    response = client.post(PREFIX+route, json=body, headers={"Authorization": "Bearer "+token})
    assert response.status_code == expected
    assert "no-store" in response.headers["cache-control"]
    data = response.json()
    if expected != 200:
        assert set(data) == {"error"}
        return
    return data


def poll(client, token, before=None):
    page = call(client, token, "poll", {} if before is None else {"before": before})
    assert set(page) == {"operations", "expires_in", "next_before"} and 0 < page["expires_in"] <= 600
    return page["operations"], page["next_before"]


def export(client, token, operation, expected=200):
    result = call(client, token, "export", {"operation": operation}, expected)
    if expected == 200:
        return pg.exported_proofs(result)


class Automatic:
    def __init__(self, status):
        self.status = status

    def before_rotation(self, trial, base, processes):
        pg.step("owner-scoped sessions before guest settlement")
        db = trial.db
        fixed = trial.incumbent["operation"]
        self.ordinary, self.zap = pg.sql(db, "SELECT operation FROM personal_payment "
                                       "WHERE guest_since IS NOT NULL ORDER BY zap_event IS NOT NULL").splitlines()
        assert pg.sql(db, "SELECT count(guest_auto_since) FROM personal_payment") == "1"
        assert pg.sql(db, "SELECT count(*) FROM guest_automatic_inbox", role="cas_inbox") == "0"
        for role in ["cas_web", "cas_delivery", "cas_signer", "cas_metrics"]:
            assert pg.sql(db, f"SELECT has_table_privilege('{role}', 'guest_automatic_inbox', 'select')") == "f"
        assert pg.sql(db, "SELECT has_table_privilege('cas_inbox','personal_payment','select')") == "f"
        assert pg.sql(db, "SELECT count(*) FROM guest_automatic_permission") == "1"
        for role in ["cas_web", "cas_delivery", "cas_signer", "cas_metrics", "cas_inbox", "cas_claimant"]:
            assert pg.sql(db, f"SELECT has_table_privilege('{role}', 'guest_automatic_permission', "
                          "'select, update, delete, truncate')") == "f"
        pg.sql(db, "UPDATE personal_payment SET guest_auto_since=NULL WHERE guest_auto_since IS NOT NULL",
               role="cas_claimant", ok=False)
        with ExitStack() as stack:
            owner, guest, outsider, temporary, changes = [
                stack.enter_context(pg.connect(trial.root, base, i)) for i in range(20, 25)]
            pg.step("session isolation")
            session(outsider, PrivateKey(), 401)
            self.first = session(owner, trial.owner)
            self.second = session(guest, trial.guest)
            assert self.first != self.second
            assert poll(owner, self.first) == ([fixed], None)
            assert poll(guest, self.second) == ([], None)
            export(guest, self.second, self.ordinary, 404)
            assert pg.commitment(export(owner, self.first, fixed)) == trial.incumbent_digest
            pg.step("issue original guest ordinary and zap")
            trial.adapter.settlement_requests.put_nowait(2)
            pg.wait_for(lambda: trial.issued(3), processes, "guest settlement")
            assert pg.sql(db, "SELECT operation FROM guest_automatic_inbox", role="cas_inbox") == self.ordinary
            assert poll(guest, self.second) == ([self.ordinary], None)
            assert poll(owner, self.first) == ([fixed], None)
            assert poll(guest, self.second, fixed) == ([], None)
            assert poll(owner, self.first, self.ordinary) == ([], None)
            export(owner, self.first, self.ordinary, 404)
            export(guest, self.second, fixed, 404)
            export(guest, self.second, self.zap, 404)
            call(outsider, self.second, "poll", {"owner": pg.pub(trial.owner)}, 400)
            call(outsider, self.first, "export", {"operation": self.ordinary, "alias": "second"}, 400)
            pg.step("original unspent proofs and pending controls")
            self.status.fault = "short"
            export(temporary, self.second, self.ordinary, 503)
            self.status.fault = "pending"
            export(temporary, self.second, self.ordinary, 409)
            self.status.fault = None
            self.digest = pg.commitment(export(temporary, self.second, self.ordinary))
            assert pg.commitment(pg.export(temporary, trial.guest, self.ordinary)) == self.digest
            assert pg.commitment(export(temporary, self.second, self.ordinary)) == self.digest
            pg.step("suspend during status request")
            target = " WHERE pubkey=(SELECT owner FROM address WHERE guest_since IS NOT NULL)"
            self.status.on_status = lambda: pg.sql(db, "UPDATE account SET suspended_at=now()"+target)
            export(changes, self.second, self.ordinary, 404)
            assert self.status.on_status is None
            assert poll(changes, self.second) == ([], None)
            assert pg.commitment(pg.export(changes, trial.guest, self.ordinary)) == self.digest
            pg.sql(db, "UPDATE account SET suspended_at=NULL"+target)
            pg.sql(db, "UPDATE address SET active=false WHERE guest_since IS NOT NULL")
            assert poll(changes, self.second) == ([], None)
            export(changes, self.second, self.ordinary, 404)
            pg.sql(db, "UPDATE address SET active=true WHERE guest_since IS NOT NULL")
            assert poll(changes, self.second) == ([self.ordinary], None)
            self.issued = pg.backup(db, "issued")
            pg.step("logical restore without unattended permissions")
            archive = trial.root / "issued.dump"
            pg.run(pg.PG / "pg_dump", "-h", db, "-U", "fixture", "-d", pg.DATABASE,
                   "--format=custom", "--exclude-table-data=public.guest_automatic_permission",
                   "--file", archive)
            pg.run(pg.PG / "createdb", "-h", db, "-U", "fixture", "guest_logical")
            pg.run(pg.PG / "pg_restore", "-h", db, "-U", "fixture", "-d", "guest_logical",
                   "--exit-on-error", archive)
            counts = pg.run(pg.PG / "psql", "-XqAtw", "-h", db, "-U", "fixture", "-d", "guest_logical",
                            "-v", "ON_ERROR_STOP=1", "-c", "SELECT count(*) FROM personal_issuance;"
                            "SELECT count(guest_auto_since) FROM personal_payment;"
                            "SELECT count(*) FROM guest_automatic_permission;"
                            "SET ROLE cas_inbox; SELECT count(*) FROM guest_automatic_inbox;")
            assert counts.splitlines() == [b"3", b"1", b"0", b"0"]
            print("PASS logical restore retained three issued sets and no automatic guest permission")
        print("PASS scoped sessions, both originals, pending and incomplete holds, zap and cross-owner denials, suspension during export")

    def after_rotation(self, trial, base):
        pg.step("same session after route rotation")
        with pg.connect(trial.root, base, 25) as client:
            assert poll(client, self.second) == ([], None)
            export(client, self.second, self.ordinary, 404)
            assert poll(client, self.first) == ([trial.incumbent["operation"]], None)
            assert pg.commitment(pg.export(client, trial.guest, self.ordinary)) == self.digest
        print("PASS route rotation stops automatic access and preserves signed manual recovery")

    def after_physical_restore(self, trial):
        # The backup pre-dates rotation and contains a valid paid row.
        # No reconstructed journal row or cutoff change can mask this case.
        pg.step("post-issuance physical restore with original policy")
        with pg.recovered(self.issued) as db, pg.ingress(trial.root, trial.binary.parent) as base:
            trial.db = db
            assert trial.issued(3)
            assert pg.sql(db, "SELECT count(*) FROM personal_payment WHERE guest_auto_since IS NOT NULL "
                          "AND paid_at IS NOT NULL AND NOT restore_only") == "1"
            assert pg.sql(db, "SELECT count(*) FROM address WHERE active") == "2"
            with trial.services(fallback=True), pg.connect(trial.root, base, 27) as client:
                fresh = session(client, trial.guest)
                ids, cursor = poll(client, fresh)
                print("Restored guest IDs eligible for automatic sync", len(ids), flush=True)
                assert not ids and cursor is None
                assert pg.sql(db, "SELECT count(*) FROM guest_automatic_permission") == "0"
                export(client, fresh, self.ordinary, 404)
                assert pg.commitment(pg.export(client, trial.guest, self.ordinary)) == self.digest
                assert pg.commitment(pg.export(client, trial.guest, self.zap)) == trial.receipts[self.zap]
        print("PASS post-issuance restore retains both original proof sets for manual collection only")

    def after_recovery(self, trial, base):
        pg.step("no restored automatic authority")
        assert pg.sql(trial.db, "SELECT count(guest_auto_since) FROM personal_payment") == "0"
        with pg.connect(trial.root, base, 26) as client:
            call(client, self.second, "poll", {}, 401)
            fresh = session(client, trial.guest)
            assert poll(client, fresh) == ([], None)
            for op in [self.ordinary, self.zap]:
                export(client, fresh, op, 404)
            assert trial.receipts[self.ordinary] == self.digest
        print("PASS no automatic access to either recovered guest receipt under the restricted fallback")


def transition(trial, base):
    pg.step("prepare existing manual installation")
    candidate = trial.binary
    trial.binary = trial.fallback
    trial.migrate(31)
    with trial.services() as processes, pg.connect(trial.root, base, 31) as first, \
            pg.connect(trial.root, base, 32) as second, pg.connect(trial.root, base, 33) as payer:
        pg.bind(first, trial.owner, "first", trial.first_key)
        pg.bind(second, trial.guest, "second", trial.original)
        pg.invoice(payer, "second")
        trial.adapter.settlement_requests.put_nowait(1)
        pg.wait_for(lambda: trial.issued(1), processes, "legacy guest issuance")
        legacy = pg.listing(second, trial.guest)[0]["operation"]
        original = pg.commitment(pg.export(second, trial.guest, legacy))
        session(second, trial.guest, 401)
    pg.step("upgrade in place without opening guest automation")
    trial.binary = candidate
    trial.migrate(32)
    with trial.services() as processes, pg.connect(trial.root, base, 34) as second:
        session(second, trial.guest, 401)
        assert pg.commitment(pg.export(second, trial.guest, legacy)) == original
        pg.invoice(second, "second")
        trial.adapter.settlement_requests.put_nowait(1)
        pg.wait_for(lambda: trial.issued(2), processes, "disabled issuance")
    pg.step("opt in with future cutoff")
    trial.policy[CUTOFF] = "253402300799"
    with trial.services() as processes, pg.connect(trial.root, base, 35) as second:
        pg.invoice(second, "second")
        trial.adapter.settlement_requests.put_nowait(1)
        pg.wait_for(lambda: trial.issued(3), processes, "pre-cutoff issuance")
        future = session(second, trial.guest)
        assert poll(second, future) == ([], None)
        historical = {p["operation"] for p in pg.listing(second, trial.guest)}
        assert len(historical) == 3 and legacy in historical
        assert pg.sql(trial.db, "SELECT count(guest_auto_since) FROM personal_payment") == "0"
    pg.step("new ordinary receipts after explicit opt-in")
    since = trial.policy["CAS_GUEST_SINCE_UNIX"]
    trial.policy[CUTOFF] = since
    with trial.services() as processes, pg.connect(trial.root, base, 36) as second, \
            pg.connect(trial.root, base, 37) as device, pg.unix_client(trial.root / "edge.sock") as seed:
        call(second, future, "poll", {}, 401)
        enabled = session(second, trial.guest)
        assert poll(second, enabled) == ([], None)
        for operation in historical:
            export(second, enabled, operation, 404)
        assert pg.commitment(pg.export(second, trial.guest, legacy)) == original
        # Populate genuine obligations through the disposable web socket.
        # Poll and export through the unchanged HTTPS ingress.
        assert len({pg.invoice(seed, "second") for _ in range(51)}) == 51
        trial.adapter.settlement_requests.put_nowait(51)
        pg.wait_for(lambda: trial.issued(54), processes, "backlog issuance", timeout=120)
        trial.pause.touch()
        pg.step("guest pagination and exact proof identity")
        expected = pg.sql(trial.db, "SELECT operation FROM guest_automatic_inbox "
                          "ORDER BY created_at DESC,operation DESC", role="cas_inbox").splitlines()
        assert len(expected) == len(set(expected)) == 51 and historical.isdisjoint(expected)
        assert poll(device, enabled) == (expected[:50], expected[49])
        assert poll(device, enabled, expected[49]) == (expected[50:], None)
        assert poll(device, enabled, legacy) == ([], None)
        assert poll(device, enabled, expected[50]) == ([], None)
        latest = expected[0]
        original_new = pg.commitment(export(device, enabled, latest))
        assert pg.commitment(pg.export(device, trial.guest, latest)) == original_new
        proofs = export(device, enabled, expected[50])
        assert pg.commitment(proofs) == pg.commitment(pg.export(device, trial.guest, expected[50]))
        pg.redeem(trial.adapter.mint, proofs, trial.original, trial.latest, trial.rate)
        export(device, enabled, expected[50], 409)
        pg.export(device, trial.guest, expected[50], 409)
        assert pg.sql(trial.db, "SELECT count(*) FROM personal_payment_job WHERE kind='private_delivery' "
                      "AND next_attempt_at='infinity'") == "54"
    print("PASS old release, disabled and pre-cutoff receipts stayed manual, two guest pages, exact original spent once")
    pg.step("hold an original after journal recovery")
    trial.restore(latest)
    trial.restore(latest)
    assert pg.sql(trial.db, "SELECT count(*) FROM guest_automatic_inbox") == "50"
    with trial.services(), pg.connect(trial.root, base, 38) as second:
        fresh = session(second, trial.guest)
        export(second, fresh, latest, 404)
        assert poll(second, fresh) == (expected[1:], None)
        assert pg.commitment(pg.export(second, trial.guest, latest)) == original_new
    pg.step("change automatic policy without reopening past admissions")
    trial.policy[CUTOFF] = str(int(since)+1)
    with trial.services(), pg.connect(trial.root, base, 39) as second:
        fresh = session(second, trial.guest)
        assert poll(second, fresh) == ([], None)
        export(second, fresh, expected[1], 404)
    pg.step("restricted return to manual inbox on additive schema")
    del trial.policy[CUTOFF]
    trial.binary = trial.fallback
    with trial.services(fallback=True), pg.connect(trial.root, base, 40) as second:
        call(second, fresh, "poll", {}, 401)
        session(second, trial.guest, 401)
        assert pg.commitment(pg.export(second, trial.guest, legacy)) == original
        assert pg.commitment(pg.export(second, trial.guest, latest)) == original_new
        assert pg.sql(trial.db, "SELECT count(*) FROM address WHERE kind='free'") == "2"
        assert trial.issued(54) and len(trial.adapter.issued) == len(trial.adapter.quotes) == 54
    print("PASS duplicate journal import held, changed cutoff excluded old authority, original manual proofs on restricted rollback")


def trial_main():
    if not __debug__ or os.getuid() == 0 or [name for _, name in socket.if_nameindex()] != ["lo"]:
        raise RuntimeError("isolated trial required")
    support, binary, fallback = map(Path, sys.argv[1:])
    with pg.fixture(support, binary, 0) as (adapter, mint), pg.local_status(adapter.root, adapter.mint) as status:
        trial = pg.Rehearsal(adapter, mint, binary, fallback, binary.parent / "tools/postgres")
        trial.policy.update(CAS_INBOX_AUTOMATIC_ENABLED="yes", CAS_DELIVERY_NEW_SINCE_UNIX="1")
        checks = Automatic(status)
        mode = os.environ["CAS_TEST_GUEST_MODE"]
        with pg.disposable_postgres(adapter.root, pg.PG, binary.parent), pg.ingress(adapter.root, binary.parent) as base:
            if mode == "--guest-transition":
                transition(trial, base)
            else:
                assert mode == "--guest-automatic"
                trial.policy[CUTOFF] = trial.policy["CAS_GUEST_SINCE_UNIX"]
                trial.initial(base, automatic=checks)
        if mode == "--guest-automatic":
            checks.after_physical_restore(trial)
            trial.replay(status, automatic=checks)
            assert len(adapter.issued) == 3
        assert adapter.reserve.pay_attempts == 0 and not adapter.errors
    print("PASS no reissue or outgoing reserve payment")


if __name__ == "__main__":
    try:
        trial_main()
    except Exception as error:
        trace = sys.exc_info()[2]
        lines = []
        while trace:
            lines.append(Path(trace.tb_frame.f_code.co_filename).name+":"+str(trace.tb_lineno))
            trace = trace.tb_next
        print("FAIL", pg.stage, type(error).__name__, " ".join(lines[-7:]), file=sys.stderr)
        sys.exit(1)
