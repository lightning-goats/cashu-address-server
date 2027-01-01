#!/usr/bin/env python3
"""Capture one encrypted manual binding or import it into a fenced earlier copy.

No wallet keys, consent, jobs, transactions, SQL dumps or signed challenges are
imported. The operator signs the ciphertext independently. Recovery requires the
latest signed digest from a separate inventory, never one chosen by this file.
"""
import argparse
import hashlib
import hmac
import json
import os
from pathlib import Path
import re
import subprocess
import sys

MAX_BYTES = 8 * 1024 * 1024
CONTEXT = "cas-guest-history-v1"
CAPTURE = r"""
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT jsonb_build_object(
  'version', 1, 'account', to_jsonb(u), 'address', to_jsonb(a),
  'routes', (SELECT jsonb_agg(to_jsonb(r) ORDER BY r.version)
             FROM public.wallet_route r WHERE (r.domain,r.owner) = (a.domain,a.owner)))
FROM public.address a JOIN public.account u ON u.pubkey = a.owner
WHERE a.domain = :'domain' AND a.guest_since IS NOT NULL AND a.kind='free'
  AND NOT EXISTS (SELECT 1 FROM public.address b WHERE b.owner=a.owner
                  AND (b.domain,b.name) <> (a.domain,a.name))
  AND NOT EXISTS (SELECT 1 FROM public.wallet_route b WHERE b.owner=a.owner
                  AND b.domain <> a.domain);
COMMIT;
"""
IMPORT_START = r"""
BEGIN;
LOCK TABLE public.account, public.address, public.wallet_route IN SHARE ROW EXCLUSIVE MODE;
CREATE TEMP TABLE guest_transfer (encoded text) ON COMMIT DROP;
COPY guest_transfer FROM STDIN;
{encoded}
\.
CREATE TEMP VIEW guest_source AS SELECT
    convert_from(decode(encoded, 'hex'), 'UTF8')::jsonb AS entry FROM guest_transfer;
"""
NEW_BINDING = r"""
-- Plain inserts reject any existing account, conflicting alias or history.
-- Never overwrite a suspension or silently promote a recovered route.
INSERT INTO public.account SELECT row.*
  FROM guest_source, jsonb_populate_record(NULL::public.account, entry->'account') AS row;
INSERT INTO public.address(domain, name, owner, kind, active, guest_since)
  SELECT r.domain,r.name,r.owner,r.kind,false,r.guest_since
  FROM guest_source, jsonb_populate_record(NULL::public.address, entry->'address') AS r;
INSERT INTO public.wallet_route SELECT r.* FROM guest_source,
  jsonb_populate_recordset(NULL::public.wallet_route, entry->'routes') AS r ORDER BY r.version;
COMMIT;
"""
COMPLETE_BOUND = r"""
-- No existing key, ciphertext, identity, suspension or alias may be
-- replaced. Only an exact, *strict* prefix is eligible for completion.
DO $restore$
DECLARE
    snapshot jsonb;
    binding public.address;
    expected public.account;
    present bigint;
BEGIN
    SELECT entry INTO STRICT snapshot FROM guest_source;
    binding := jsonb_populate_record(NULL::public.address, snapshot->'address');
    expected := jsonb_populate_record(NULL::public.account, snapshot->'account');
    IF NOT EXISTS (SELECT FROM public.account u WHERE u = expected)
       OR NOT EXISTS (SELECT FROM public.address a
                      WHERE (a.domain,a.name,a.owner,a.kind,a.guest_since) =
                            (binding.domain,binding.name,binding.owner,binding.kind,binding.guest_since))
       OR EXISTS (SELECT FROM public.address a WHERE a.owner=binding.owner
                  AND (a.domain,a.name) <> (binding.domain,binding.name)) THEN
        RAISE EXCEPTION 'guest binding conflict';
    END IF;
    SELECT count(*) INTO present FROM public.wallet_route r WHERE r.owner=binding.owner;
    IF present < 1 OR present >= jsonb_array_length(snapshot->'routes') OR EXISTS (
        SELECT FROM public.wallet_route r WHERE r.owner=binding.owner AND
            (r.domain <> binding.domain OR r.version > present OR NOT EXISTS (
                SELECT FROM jsonb_populate_recordset(NULL::public.wallet_route, snapshot->'routes') s
                WHERE r IS NOT DISTINCT FROM s))
    ) THEN
        RAISE EXCEPTION 'route sequence conflict';
    END IF;
    UPDATE public.address SET active=false
        WHERE (owner,domain,name)=(binding.owner,binding.domain,binding.name);
    INSERT INTO public.wallet_route SELECT s.*
        FROM jsonb_populate_recordset(NULL::public.wallet_route, snapshot->'routes') s
        WHERE s.version > present ORDER BY s.version;
END;
$restore$;
COMMIT;
"""


def check(condition):
    if not condition:
        raise ValueError("inconsistent history")


def call(command, data=b""):
    result = subprocess.run(command, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            check=True, timeout=40)
    check(len(result.stdout) <= MAX_BYTES)
    return result.stdout


def validate(data, domain):
    obj = json.loads(data)
    check(set(obj) == {"version", "account", "address", "routes"} and obj["version"] == 1)
    record = obj["address"]
    owner = record["owner"]
    check(record["kind"] == "free" and record["domain"] == domain)
    check(0 < record["guest_since"] <= 253402300799 and obj["account"]["pubkey"] == owner)
    check(re.fullmatch(r"\\x[0-9a-f]{64}", owner))
    check(obj["routes"] and isinstance(obj["routes"], list))
    for version, route in enumerate(obj["routes"], 1):
        check(route["owner"] == owner and route["domain"] == domain)
        check(route["version"] == version and route["public_request"] is None)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["capture", "restore"])
    parser.add_argument("--psql", required=True, type=Path)
    parser.add_argument("--socket", required=True, type=Path)
    parser.add_argument("--database", required=True)
    parser.add_argument("--user", required=True)
    parser.add_argument("--domain", required=True)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--recipient", type=Path)
    parser.add_argument("--identity", type=Path)
    parser.add_argument("--allowed-signers", type=Path)
    parser.add_argument("--signature", type=Path)
    parser.add_argument("--expected-sha256")
    parser.add_argument("--fenced-copy", action="store_true")
    parser.add_argument("--complete-bound-routes", action="store_true",
                        help="accept only an identical, shorter route history in an already bound copy")
    args = parser.parse_args()
    check(args.socket.is_absolute() and args.socket.is_dir() and args.psql.is_absolute())
    check(all(re.fullmatch("[a-zA-Z_][a-zA-Z_0-9]{0,62}", name)
              for name in [args.database, args.user]))
    check(re.fullmatch("[a-z0-9][a-z0-9.-]{0,252}", args.domain))
    for name in tuple(os.environ):
        if name.startswith("PG"):
            del os.environ[name]
    psql = [args.psql, "-XqAtw", "-h", args.socket, "-d", args.database, "-U", args.user,
            "-v", "ON_ERROR_STOP=1", "-v", "domain=" + args.domain]
    if args.action == "capture":
        check(args.recipient and not args.fenced_copy and not args.complete_bound_routes)
        data = call(psql, CAPTURE.encode())
        validate(data, args.domain)
        encrypted = call(["age", "-R", args.recipient], data)
        with args.archive.open("xb") as dest:
            dest.write(encrypted)
            dest.flush()
            os.fsync(dest.fileno())
        print(hashlib.sha256(encrypted).hexdigest())
        return
    check(args.fenced_copy and args.allowed_signers and args.signature and args.identity)
    check(args.expected_sha256 and args.archive.stat().st_size <= MAX_BYTES)
    encrypted = args.archive.read_bytes()
    check(hmac.compare_digest(hashlib.sha256(encrypted).hexdigest(), args.expected_sha256))
    call(["ssh-keygen", "-Y", "verify", "-f", args.allowed_signers, "-I", "cas-recovery",
          "-n", CONTEXT, "-s", args.signature], encrypted)
    data = call(["age", "-d", "-i", args.identity], encrypted)
    validate(data, args.domain)
    finish = COMPLETE_BOUND if args.complete_bound_routes else NEW_BINDING
    call(psql, (IMPORT_START.format(encoded=data.hex()) + finish).encode())
    print("Restored inactive binding. Admission and Direct Cashu consent remain closed.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
        sys.exit("Guest history refused. Check the fenced checkpoint and independent inventory.")
