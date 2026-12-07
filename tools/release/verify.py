#!/usr/bin/env python3
"""Verify a native CAS rehearsal bundle without extracting or running it."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tarfile


SHA256 = r"[0-9a-f]{64}"
NAME = r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*"
TARGET = "x86_64-unknown-linux-musl"
REQUIRED_FILES = {
    "build.json", "cashu-address-server", "dependencies.json", "elf.txt",
    "deploy/native/roles.sql", "docs/native-staging.md",
}


def check_signature(checksum, signature, keyring, fingerprint):
    result = subprocess.run(
        ["gpgv", "--keyring", str(keyring.resolve(strict=True)), "--status-fd", "1",
         str(signature.resolve(strict=True)), "-"],
        input=checksum,
        capture_output=True,
        check=False,
    )
    valid = [line.split() for line in result.stdout.decode("ascii", errors="replace").splitlines()
             if line.startswith("[GNUPG:] VALIDSIG ")]
    # The final field identifies the primary key when a signing subkey was
    # used. Match the pinned primary fingerprint in either case.
    if result.returncode or len(valid) != 1 or valid[0][-1] != fingerprint:
        raise ValueError("checksum signature does not match the expected release key")


def check_contents(source, root, revision, target):
    with tarfile.open(fileobj=source, mode="r:gz") as archive:
        entries = set()
        files = {}
        for member in archive:
            name = member.name
            regular = member.type in (tarfile.REGTYPE, tarfile.AREGTYPE)
            if (name in entries or not re.fullmatch(NAME, name)
                    or any(part in {".", ".."} for part in name.split("/"))
                    or (name != root and not name.startswith(root + "/"))
                    or not (regular or member.isdir())):
                raise ValueError("archive has an invalid or duplicate entry")
            entries.add(name)
            if regular:
                files[name.removeprefix(root + "/")] = member
        if root not in entries or root in files or not REQUIRED_FILES <= files.keys():
            raise ValueError("archive is missing required release files")
        listing = files.pop("SHA256SUMS", None)
        if listing is None:
            raise ValueError("archive is missing SHA256SUMS")
        with archive.extractfile(listing) as contents:
            manifest = contents.read().decode("ascii")
        hashes = {}
        for line in manifest.splitlines():
            match = re.fullmatch(rf"({SHA256})  \./({NAME})", line)
            if not match or match[2] in hashes:
                raise ValueError("archive has an invalid file checksum record")
            hashes[match[2]] = match[1]
        if hashes.keys() != files.keys():
            raise ValueError("file checksums do not cover exactly the archive files")
        for name, member in files.items():
            with archive.extractfile(member) as content:
                digest = hashlib.file_digest(content, "sha256").hexdigest()
            if digest != hashes[name]:
                raise ValueError(f"file checksum mismatch for {name}")
        with archive.extractfile(files["build.json"]) as content:
            build = json.load(content)
        if not isinstance(build, dict) or any(build.get(key) != value for key, value in {
            "git_sha": revision, "target": target, "deployment_class": "isolated-rehearsal",
        }.items()):
            raise ValueError("build metadata does not match the expected rehearsal")


def verify(archive, keyring, revision, target, fingerprint):
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("expected a full source commit")
    if target != TARGET:
        raise ValueError("unsupported rehearsal target")
    if not re.fullmatch(r"[0-9A-F]{40}", fingerprint):
        raise ValueError("expected a full uppercase OpenPGP primary fingerprint")
    root = f"cashu-address-server-{revision[:12]}-{target}"
    if archive.name != root + ".tar.gz":
        raise ValueError("archive filename does not match the source commit and target")
    checksum_path = archive.with_name(archive.name + ".sha256")
    signature = checksum_path.with_name(checksum_path.name + ".asc")
    checksum = checksum_path.read_bytes()
    check_signature(checksum, signature, keyring, fingerprint)
    match = re.fullmatch(rf"({SHA256})  {re.escape(archive.name)}\n", checksum.decode("ascii"))
    if not match:
        raise ValueError("signed checksum must contain exactly the expected archive filename")
    with archive.open("rb") as source:
        digest = hashlib.file_digest(source, "sha256").hexdigest()
        if digest != match[1]:
            raise ValueError("archive checksum does not match the signed checksum")
        source.seek(0)
        check_contents(source, root, revision, target)
    return {"archive": archive.name, "sha256": digest, "git_sha": revision,
            "target": target, "signer": fingerprint}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--keyring", required=True, type=Path,
                        help="keyring containing the independently verified public release key")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--fingerprint", required=True)
    args = parser.parse_args()
    try:
        result = verify(args.archive, args.keyring, args.revision, args.target, args.fingerprint)
    except (OSError, ValueError, EOFError, tarfile.TarError) as error:
        parser.exit(1, f"Verification failed: {error}\n")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
