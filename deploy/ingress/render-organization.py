#!/usr/bin/env python3
"""Render one reviewed TLS vhost from a live organization-manifest export."""

from hashlib import sha256
import argparse
import ipaddress
import json
from pathlib import Path
import re
import time


LABEL = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")
PATH = re.compile(r"/[A-Za-z0-9_./-]+")


def valid_domain(domain):
    labels = domain.split(".")
    if len(domain) > 248 or len(labels) < 2:
        return False
    if not all(LABEL.fullmatch(label) for label in labels) or not labels[-1][0].isalpha():
        return False
    try:
        ipaddress.ip_address(domain)
    except ValueError:
        return True
    return False


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("manifest", type=Path)
parser.add_argument("domain")
parser.add_argument("--certificate-root", default="/etc/letsencrypt/live")
parser.add_argument("--socket-root", default="/run")
args = parser.parse_args()

if not valid_domain(args.domain) or any(
    not PATH.fullmatch(path) or ".." in Path(path).parts for path in (args.certificate_root, args.socket_root)
):
    parser.error("invalid domain or path")

rows = json.loads(args.manifest.read_text())
matches = [entry for entry in rows if entry["domain"] == args.domain]
if len(matches) != 1 or int(matches[0]["verified_until_unix"]) <= time.time():
    parser.error("domain missing from the currently verified manifest")

domain = args.domain
key = sha256(domain.encode("ascii")).hexdigest()[:20]
cert = f"{args.certificate_root.rstrip('/')}/{domain}"
socket = f"{args.socket_root.rstrip('/')}/cas-org-web-{key}/http.sock"
template = Path(__file__).with_name("organization-vhost.conf.in").read_text()
for name, value in {"@DOMAIN@": domain, "@CERT@": cert, "@SOCKET@": socket}.items():
    template = template.replace(name, value)
print(template, end="")
