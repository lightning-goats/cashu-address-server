"""Build or check the exact two #109 offline browser variants as one unit."""
import argparse
import hashlib
import io
import os
from pathlib import Path
import re
import socket
import subprocess
import tarfile
from tempfile import TemporaryDirectory


WALLET = "c879c868e716e261d8cd8d5858b2626131b05164"
LISTENER = "cb7d1b6bf90460aa737cf23d73d3900691b9c1b2"
VARIANTS = {
    "with-link": "174b3adcdaf877d5fd9590db68677ba3dcb4370ca9ed4e60869ce496021bd364",
    "without-link": "0615efb803903d6a95dbbf49b1ec598616bc1834199619c04398df6474f10a3d",
}
RETIRE = "2fbba7b6c4f392bf23d42ec56087c72d60e2f20c62f71d284378ba32909f0556"
LICENSE = "ea627a404cfb1d47b11b78dbf85d60089e28273b927c350f9d7e9ea5d49495f8"
PIN = "e520d968e5696869d8f5670204dc23d5b5632b493c8d5f241783f40dc2f4b8cd"
SOURCE = f"isolated-rehearsal-only\nwallet={WALLET}\nrequires-separate-listener={LISTENER}\n".encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def manifest(files):
    return "".join(f"{digest(files[name])}  {name}\n" for name in sorted(files)).encode()


def validate(files):
    assert files["SOURCE"] == SOURCE and digest(files["LICENSE"]) == LICENSE
    assert digest(files["retire-worker.js"]) == RETIRE
    for label, expected in VARIANTS.items():
        prefix = label + "/"
        variant = {k[len(prefix):]: v for k, v in files.items() if k.startswith(prefix)}
        assert len(variant) == 22 and all(re.fullmatch(r"[A-Za-z0-9.-]+", k) for k in variant)
        assert digest(manifest(variant)) == expected
    assert len(files) == 47


def package(files):
    validate(files)
    contents = {**files, "SHA256SUMS": manifest(files)}
    out = io.BytesIO()
    # Uncompressed USTAR fixes the output across gzip versions. No host
    # paths, identities, timestamps, variable modes or extra members.
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for name, data in sorted(contents.items()):
            entry = tarfile.TarInfo(name)
            entry.size, entry.mode = len(data), 0o600
            archive.addfile(entry, io.BytesIO(data))
    return out.getvalue()


def build(repo):
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    git = ["git", "-C", str(repo)]
    assert subprocess.check_output([*git, "rev-parse", "HEAD"]).decode().strip() == WALLET
    assert not subprocess.check_output([*git, "status", "--porcelain"])
    with TemporaryDirectory() as work:
        root = Path(work)
        source = subprocess.check_output([*git, "archive", WALLET, "--", "LICENSE", "wallet",
                                          "web/vendor/jsQR.js", "web/vendor/jsQR.LICENSE",
                                          "web/vendor/qrcode.js", "web/vendor/qrcode.LICENSE"])
        with tarfile.open(fileobj=io.BytesIO(source), mode="r:") as archive:
            archive.extractall(root, filter="data")
        wallet = root / "wallet"
        env = {"HOME": work, "PATH": os.environ["PATH"], "LC_ALL": "C"}
        npm = dict(env, npm_config_cache=str(Path(os.environ["npm_config_cache"]).resolve(strict=True)))
        subprocess.run(["npm", "ci", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"],
                       env=npm, cwd=wallet, check=True)
        files = {"SOURCE": SOURCE, "LICENSE": (root/"LICENSE").read_bytes(),
                 "retire-worker.js": (wallet/"operator/retire-worker.js").read_bytes()}
        for label in VARIANTS:
            options = dict(env, WALLET_RUNTIME_CONFIG="yes", WALLET_CAS_RECEIVE="yes",
                           WALLET_MULTIPLE_ACCOUNTS="yes", WALLET_DIRECT_CASHU="yes",
                           WALLET_AUTOMATIC_INBOX="yes", WALLET_INTERNAL_ONLY="yes",
                           WALLET_DELIVERY_RELAY="wss://relay.example.com")
            if label == "with-link":
                options["WALLET_AGENT_BRIDGE"] = "wss://wallet-agent.example.invalid/wallet-link"
            subprocess.run(["node", "build.mjs"], cwd=wallet, env=options, check=True)
            directory = (wallet/"dist").rename(wallet/label)
            for item in directory.iterdir():
                assert not item.is_symlink() and item.is_file()
                files[label+"/"+item.name] = item.read_bytes()
        return package(files)


def unpack(source, destination):
    assert source.is_file() and not source.is_symlink()
    with source.open("rb") as stream:
        data = stream.read(8*1024*1024 + 1)
    if len(data) > 8*1024*1024 or digest(data) != PIN:
        raise SystemExit("Unexpected wallet archive. Refusing extraction.")
    # Check the pinned digest before opening the tar. Only
    # write verified static members to a new private scratch directory.
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        files = {}
        for entry in archive:
            assert entry.isreg() and entry.name not in files
            files[entry.name] = archive.extractfile(entry).read()
    recorded = files.pop("SHA256SUMS")
    assert recorded == manifest(files)
    assert package(files) == data
    destination.mkdir(mode=0o700)
    for label in VARIANTS:
        (destination/label).mkdir(mode=0o700)
    for name, body in {**files, "SHA256SUMS": recorded}.items():
        with (destination/name).open("xb") as out:
            out.write(body)
    return digest(data)


def main():
    if not __debug__ or os.getuid() == 0:
        raise SystemExit("An unprivileged rehearsal account with assertions enabled is required.")
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["build", "extract"])
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    if args.action == "build":
        data = build(args.source)
        assert digest(data) == PIN
        with args.destination.open("xb") as out:
            out.write(data)
        print(digest(data))
    else:
        print(unpack(args.source, args.destination))


if __name__ == "__main__":
    main()
