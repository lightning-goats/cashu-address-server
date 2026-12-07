#!/usr/bin/env python3
"""Prepare native PostgreSQL backups and a fenced recovery instance."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile


WAL_NAME = re.compile(r"(?:[A-F0-9]{24}(?:\.partial|\.[A-F0-9]{8}\.backup)?|[A-F0-9]{8}\.history)")
LABEL = re.compile(r"[a-zA-Z0-9_-]{1,63}")


def private_directory(path):
    if path.is_symlink():
        raise ValueError("use a real protected directory")
    path = path.resolve(strict=True)
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o077:
        raise ValueError("directory must be private to its owner")
    return path


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").digest()


def archive(args):
    destination = private_directory(args.directory) / args.name
    if not WAL_NAME.fullmatch(args.name):
        raise ValueError("invalid PostgreSQL archive filename")
    with tempfile.NamedTemporaryFile(dir=destination.parent, prefix=".wal-") as pending:
        with args.source.open("rb") as source:
            shutil.copyfileobj(source, pending)
        pending.flush()
        os.fsync(pending.fileno())
        try:
            os.link(pending.name, destination)
        except FileExistsError:
            if destination.is_symlink() or digest(destination) != digest(Path(pending.name)):
                raise ValueError("archived WAL conflicts with source") from None
        sync_directory(destination.parent)


def restore_wal(args):
    if not WAL_NAME.fullmatch(args.name):
        raise ValueError("invalid PostgreSQL archive filename")
    source = private_directory(args.directory) / args.name
    if source.is_symlink() or not source.is_file():
        return 1  # PostgreSQL probes for absent later WAL and timeline-history files.
    shutil.copyfile(source, args.destination)
    return 0


def run_pg(args, command, *options, **kwargs):
    binary = args.pg_bin.resolve(strict=True) / command
    return subprocess.run([binary, *options], check=True, **kwargs)


def require_label(label):
    if not LABEL.fullmatch(label):
        raise ValueError("use a safe backup or restore point label")


def install_new_directory(staged, destination):
    # GNU mv -nT refuses an existing target, including during a concurrent backup.
    subprocess.run(["mv", "-nT", "--", staged, destination], check=True)
    if staged.exists():
        raise FileExistsError("destination already exists")
    sync_directory(destination.parent)


def base(args):
    require_label(args.label)
    directory = private_directory(args.directory)
    with tempfile.TemporaryDirectory(dir=directory, prefix=".base-") as temp:
        staged = Path(temp) / "data"
        incoming = Path(temp) / "incoming"
        run_pg(args, "pg_basebackup", "--no-password", f"--host={args.host}", f"--port={args.port}",
               f"--username={args.user}", f"--pgdata={incoming}", "--format=tar", "--wal-method=stream",
               "--manifest-checksums=SHA256", f"--label={args.label}")
        if {path.name for path in incoming.iterdir()} != {"base.tar", "pg_wal.tar", "backup_manifest"}:
            raise ValueError("backup includes an unsupported tablespace or archive format")
        staged.mkdir()
        for filename, target in [("base.tar", staged), ("pg_wal.tar", staged / "pg_wal")]:
            target.mkdir(exist_ok=True)
            with tarfile.open(incoming / filename, "r:") as contents:
                for entry in contents.getmembers():
                    if not (entry.isfile() or entry.isdir()):
                        raise ValueError("backup contains a special file or link")
                contents.extractall(target, filter="data")
        shutil.copyfile(incoming / "backup_manifest", staged / "backup_manifest")
        run_pg(args, "pg_verifybackup", staged)
        run_pg(args, "initdb", "--sync-only", "--pgdata", staged)
        install_new_directory(staged, directory / args.label)


def conf_value(value):
    if any(character in value for character in "\r\n\x00"):
        raise ValueError("invalid PostgreSQL configuration value")
    return "'" + value.replace("\\", "\\\\").replace("'", "''") + "'"


RECOVERY_LIMITS = {
    "max_connections setting": "max_connections",
    "max_worker_processes setting": "max_worker_processes",
    "max_wal_senders setting": "max_wal_senders",
    "max_prepared_xacts setting": "max_prepared_transactions",
    "max_locks_per_xact setting": "max_locks_per_transaction",
}


def recovery_limits(args, backup):
    result = run_pg(args, "pg_controldata", backup, capture_output=True, text=True,
                    env={**os.environ, "LC_ALL": "C"})
    values = dict(line.split(":", 1) for line in result.stdout.splitlines() if ":" in line)
    return "".join(f"{setting} = {int(values[label])}\n" for label, setting in RECOVERY_LIMITS.items())


def prepare(args):
    require_label(args.target)
    backup = private_directory(args.backup)
    archive_dir = private_directory(args.archive)
    socket = private_directory(args.socket)
    parent = private_directory(args.destination.parent)
    destination = parent / args.destination.name
    if destination.exists() or destination.is_symlink():
        raise FileExistsError("recovery destination already exists")
    if any(child.is_symlink() for child in backup.rglob("*")):
        raise ValueError("external tablespaces and symlinks are outside this restore contract")
    run_pg(args, "pg_verifybackup", backup)
    command = [sys.executable, str(Path(__file__).resolve()), "restore-wal", str(archive_dir)]
    if any("%" in value or "\n" in value for value in command):
        raise ValueError("invalid path in PostgreSQL restore command")
    restore_command = shlex.join(command) + " '%f' '%p'"
    with tempfile.TemporaryDirectory(dir=parent, prefix=".restore-") as temp:
        staged = Path(temp) / "data"
        shutil.copytree(backup, staged)
        for filename in ("standby.signal", "postmaster.pid", "postmaster.opts"):
            (staged / filename).unlink(missing_ok=True)
        (staged / "postgresql.auto.conf").write_text("")
        (staged / "pg_hba.conf").write_text("local all all peer\n")
        (staged / "pg_ident.conf").write_text("")
        (staged / "postgresql.conf").write_text(
            "listen_addresses = ''\narchive_mode = off\nhot_standby = on\n"
            "unix_socket_permissions = 0700\n"
            f"unix_socket_directories = {conf_value(str(socket))}\nport = {args.port}\n"
            f"restore_command = {conf_value(restore_command)}\n"
            f"recovery_target_name = {conf_value(args.target)}\n"
            "recovery_target_action = 'pause'\nrecovery_target_timeline = 'current'\n"
            + recovery_limits(args, backup)
        )
        (staged / "recovery.signal").touch(mode=0o600)
        run_pg(args, "initdb", "--sync-only", "--pgdata", staged)
        install_new_directory(staged, destination)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    target = commands.add_parser("base")
    target.add_argument("pg_bin", type=Path)
    target.add_argument("directory", type=Path)
    target.add_argument("label")
    target.add_argument("--host", required=True)
    target.add_argument("--port", type=int, default=5432, choices=range(1, 65536), metavar="PORT")
    target.add_argument("--user", required=True)
    target.set_defaults(action=base)
    for name, action in [("archive", archive), ("restore-wal", restore_wal)]:
        target = commands.add_parser(name)
        target.add_argument("directory", type=Path)
        if action is archive:
            target.add_argument("source", type=Path)
        target.add_argument("name")
        if action is restore_wal:
            target.add_argument("destination", type=Path)
        target.set_defaults(action=action)
    target = commands.add_parser("prepare")
    for argument in ("pg_bin", "backup", "archive", "destination", "socket"):
        target.add_argument(argument, type=Path)
    target.add_argument("target")
    target.add_argument("--port", type=int, default=55432, choices=range(1, 65536), metavar="PORT")
    target.set_defaults(action=prepare)
    args = parser.parse_args()
    try:
        return args.action(args) or 0
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"PITR: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
