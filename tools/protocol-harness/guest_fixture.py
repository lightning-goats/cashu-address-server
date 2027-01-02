"""Exercise the operator's offline export and independent signature checks.
Only invoked inside the disposable native test. Keys die with the fixture.
"""
import os
from pathlib import Path
import subprocess
import sys


def run(action, *, source="postgres", target="restored", directory=None, socket=None, complete=False, refuse=False,
        domain="addresses.example.com"):
    assert domain in {"addresses.example.com", "lightning-goats.com"}
    root = Path(os.environ["CAS_TEST_MINT_ROOT"])
    binaries = Path(os.environ["CAS_TEST_PG_BIN"])
    postgres = directory or Path(__file__).resolve().parents[1] / "postgres"
    archive = root / "snapshot.age"
    signer = root / "history"
    identity = root / "backup"
    trusted = root / "signers"
    recipients = root / "recipients"

    def invoke(*args, success=True):
        result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, timeout=15)
        assert (result.returncode == 0) == success, "guest recovery fixture command"
        return result.stdout

    args = [sys.executable, "-IB", postgres / "guest-history.py", action, "--psql", binaries / "psql",
            "--socket", socket or root, "--domain", domain, "--user", "fixture",
            "--archive", archive]
    if action == "capture":
        invoke("age-keygen", "-o", identity)
        recipients.write_bytes(invoke("age-keygen", "-y", identity))
        invoke("ssh-keygen", "-q", "-N", "", "-t", "ed25519", "-f", signer)
        trusted.write_bytes(b"cas-recovery " + signer.with_suffix(".pub").read_bytes())
        reference = invoke(*args, "--database", source, "--recipient", recipients)
        (root / "pinned").write_bytes(reference)
        invoke("ssh-keygen", "-Y", "sign", "-n", "cas-guest-history-v1", "-f", signer, archive)
        signer.unlink()
        return
    assert action == "restore"
    if complete:
        args += ["--complete-bound-routes"]
    args += ["--database", target, "--fenced-copy", "--identity", identity,
             "--allowed-signers", trusted]
    reference = (root / "pinned").read_text().strip()
    signature = str(archive) + ".sig"
    invoke(*args, "--expected-sha256", "0" * 64, "--signature", signature, success=False)
    invoke(*args, "--expected-sha256", reference, "--signature", trusted, success=False)
    unfenced = [arg for arg in args if arg != "--fenced-copy"]
    invoke(*unfenced, "--expected-sha256", reference, "--signature", signature, success=False)
    if complete:
        initial = [arg for arg in args if arg != "--complete-bound-routes"]
        invoke(*initial, "--expected-sha256", reference, "--signature", signature, success=False)
    if refuse:
        invoke(*args, "--expected-sha256", reference, "--signature", signature, success=False)
        return
    invoke(*args, "--expected-sha256", reference, "--signature", signature)
    invoke(*args, "--expected-sha256", reference, "--signature", signature, success=False)


if __name__ == "__main__":
    run(sys.argv[1])
