#!/usr/bin/env python3
"""Render the audited legacy-name boundary for staging. Does not apply it."""
import argparse
import hashlib
import json
from pathlib import Path
import re


LEGACY = re.compile(r"[a-z0-9._-]{1,64}\Z")
CAS = re.compile(r"[a-z0-9](?:[a-z0-9_-]{0,61}[a-z0-9])?\Z")
DOMAIN = re.compile(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?\Z")
KEY = re.compile(r"[0-9a-f]{64}\Z")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    source = args.manifest.read_bytes()
    if len(source) > 65_536:
        parser.error("route manifest exceeds 64 KiB")
    try:
        manifest = json.loads(source)
        if not isinstance(manifest, dict) or set(manifest) != {"domain", "lightning_names", "nip05"}:
            raise ValueError("manifest needs domain, lightning_names, and nip05")
        domain = manifest["domain"]
        lightning = manifest["lightning_names"]
        directory = manifest["nip05"]
        if not isinstance(domain, str) or not DOMAIN.fullmatch(domain) or ".." in domain:
            raise ValueError("invalid canonical domain")
        if not isinstance(lightning, list) or not lightning or len(lightning) > 1024:
            raise ValueError("provide the reviewed legacy Lightning names")
        if any(not isinstance(name, str) or not LEGACY.fullmatch(name) for name in lightning):
            raise ValueError("invalid legacy Lightning name")
        if len(set(lightning)) != len(lightning):
            raise ValueError("duplicate legacy Lightning name")
        if not isinstance(directory, dict) or not set(directory).issubset({"names", "relays"}):
            raise ValueError("invalid legacy NIP-05 directory")
        names = directory.get("names")
        if not isinstance(names, dict) or any(
            not LEGACY.fullmatch(name) or not isinstance(key, str) or not KEY.fullmatch(key)
            for name, key in names.items()
        ):
            raise ValueError("invalid legacy NIP-05 entries")
        relays = directory.get("relays", {})
        if not isinstance(relays, dict) or any(
            not KEY.fullmatch(key) or not isinstance(values, list)
            or any(not isinstance(relay, str) or len(relay) > 2048 for relay in values)
            for key, values in relays.items()
        ):
            raise ValueError("invalid legacy NIP-05 relay hints")
    except (ValueError, TypeError) as error:
        parser.error(str(error))

    args.output.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256(source).hexdigest()
    (args.output / "legacy-map.conf").write_text(
        f"# Route manifest SHA-256 {digest}\nmap $uri $cas_legacy_lnurl {{\n    default 0;\n"
        + "".join(f"    /.well-known/lnurlp/{name} 1;\n    /lnurlp/{name}/callback 1;\n" for name in sorted(lightning))
        + "}\n"
    )
    (args.output / "legacy-nip05.json").write_text(json.dumps(directory, sort_keys=True) + "\n")
    reserved = sorted(name for name in set(lightning) | set(names) if CAS.fullmatch(name))
    rows = ",\n".join(f"    ('{domain}', '{name}')" for name in reserved)
    sql = "-- Validate and reserve legacy names as the migration role.\nBEGIN;\n"
    if rows:
        sql += (
            "CREATE TEMP TABLE cas_manifest_name (domain text, name text, PRIMARY KEY (domain,name)) ON COMMIT DROP;\n"
            f"INSERT INTO cas_manifest_name VALUES\n{rows};\n"
            "LOCK TABLE address IN SHARE ROW EXCLUSIVE MODE;\n"
            "DO $$ BEGIN\n"
            "    IF EXISTS (SELECT 1 FROM address a JOIN cas_manifest_name USING (domain,name) WHERE a.kind <> 'reserved') THEN\n"
            "        RAISE EXCEPTION 'CAS address conflicts with reviewed legacy manifest';\n"
            "    END IF;\n"
            "END $$;\n"
            "INSERT INTO address (domain, name, kind) SELECT domain, name, 'reserved' FROM cas_manifest_name\n"
            "ON CONFLICT (domain, name) DO NOTHING;\n"
        )
    (args.output / "reserve-legacy.sql").write_text(sql + "COMMIT;\n")
    (args.output / "manifest.sha256").write_text(digest + "\n")


if __name__ == "__main__":
    main()
