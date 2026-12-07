import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
from tempfile import TemporaryDirectory
import unittest

from verify import REQUIRED_FILES, TARGET, verify


class ReleaseVerification(unittest.TestCase):
    revision = "a1" * 20

    @classmethod
    def setUpClass(cls):
        home = TemporaryDirectory()
        cls.addClassCleanup(home.cleanup)
        cls.gpg_home = Path(home.name)
        cls.addClassCleanup(
            subprocess.run, ["gpgconf", "--homedir", str(cls.gpg_home), "--kill", "gpg-agent"],
            check=True, capture_output=True,
        )
        cls.gpg("--quick-generate-key", "CAS bundle fixture", "ed25519", "cert", "1d")
        listing = cls.gpg("--with-colons", "--list-keys").decode()
        cls.fingerprint = next(line.split(":")[9] for line in listing.splitlines()
                               if line.startswith("fpr:"))
        # Use a signing subkey, as a prepared release key may do.
        cls.gpg("--quick-add-key", cls.fingerprint, "ed25519", "sign", "1d")
        cls.keyring = cls.gpg_home / "fixture-keyring.gpg"
        cls.keyring.write_bytes(cls.gpg("--export", cls.fingerprint))

    @classmethod
    def gpg(cls, *args):
        return subprocess.run(
            ["gpg", "--homedir", str(cls.gpg_home), "--batch", "--pinentry-mode",
             "loopback", "--passphrase", "", *args],
            check=True, capture_output=True,
        ).stdout

    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.name = f"cashu-address-server-{self.revision[:12]}-{TARGET}"
        self.archive = Path(root.name) / (self.name + ".tar.gz")
        self.checksum = self.archive.with_name(self.archive.name + ".sha256")
        self.signature = self.checksum.with_name(self.checksum.name + ".asc")

    def make_archive(self, *, build_revision=revision, extra=None, bad_hash=False):
        files = {name: b"fixture\n" for name in REQUIRED_FILES}
        files["build.json"] = json.dumps({
            "git_sha": build_revision, "target": TARGET,
            "deployment_class": "isolated-rehearsal",
        }).encode()
        listing = {name: hashlib.sha256(content).hexdigest() for name, content in files.items()}
        if bad_hash:
            listing["elf.txt"] = "0" * 64
        files["SHA256SUMS"] = "".join(f"{digest}  ./{name}\n" for name, digest in listing.items()).encode()
        with tarfile.open(self.archive, "w:gz") as archive:
            root = tarfile.TarInfo(self.name)
            root.type = tarfile.DIRTYPE
            archive.addfile(root)
            for name, body in files.items():
                entry = tarfile.TarInfo(f"{self.name}/{name}")
                entry.size = len(body)
                archive.addfile(entry, io.BytesIO(body))
            if extra is not None:
                archive.addfile(tarfile.TarInfo(f"{self.name}/{extra}"))
        digest = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        self.sign_checksum(f"{digest}  {self.archive.name}\n")
        return digest

    def sign_checksum(self, contents):
        self.checksum.write_text(contents, encoding="ascii")
        self.gpg("--yes", "--local-user", self.fingerprint, "--armor", "--detach-sign",
                 "--output", str(self.signature), str(self.checksum))

    def verify(self, fingerprint=None):
        return verify(self.archive, self.keyring, self.revision, TARGET,
                      fingerprint or self.fingerprint)

    def test_accepts_signed_bundle_and_reports_exact_identity(self):
        digest = self.make_archive()
        self.assertEqual(self.verify(), {
            "archive": self.archive.name, "sha256": digest, "git_sha": self.revision,
            "target": TARGET, "signer": self.fingerprint,
        })
        self.assertEqual(len(list(self.archive.parent.iterdir())), 3)

    def test_rejects_wrong_signer_or_modified_signed_checksum(self):
        self.make_archive()
        with self.assertRaisesRegex(ValueError, "expected release key"):
            self.verify("F" * 40)
        with self.checksum.open("ab") as output:
            output.write(b"\n")
        with self.assertRaisesRegex(ValueError, "expected release key"):
            self.verify()

    def test_rejects_another_archive_name_or_modified_archive(self):
        digest = self.make_archive()
        self.sign_checksum(f"{digest}  other.tar.gz\n")
        with self.assertRaisesRegex(ValueError, "expected archive filename"):
            self.verify()
        self.sign_checksum(f"{digest}  {self.archive.name}\n")
        with self.archive.open("ab") as output:
            output.write(b"\n")
        with self.assertRaisesRegex(ValueError, "signed checksum"):
            self.verify()

    def test_rejects_wrong_metadata_or_incomplete_file_checksums(self):
        self.make_archive(build_revision="a1" * 6 + "00" * 14)
        with self.assertRaisesRegex(ValueError, "build metadata"):
            self.verify()
        self.make_archive(extra="unlisted")
        with self.assertRaisesRegex(ValueError, "exactly the archive files"):
            self.verify()
        self.make_archive(bad_hash=True)
        with self.assertRaisesRegex(ValueError, "file checksum mismatch"):
            self.verify()

    def test_rejects_duplicate_archive_entries(self):
        self.make_archive(extra="build.json")
        with self.assertRaisesRegex(ValueError, "duplicate entry"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
