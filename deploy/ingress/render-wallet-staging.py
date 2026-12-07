#!/usr/bin/env python3
"""Render the disposable wallet-test vhosts for operator review."""

import argparse
from ipaddress import IPv6Address, ip_address, ip_network
from pathlib import Path
import re


LABEL = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")


def hostname(value):
    labels = value.split(".")
    if (len(value) > 248 or len(labels) < 2 or not labels[-1][:1].isalpha()
            or not all(LABEL.fullmatch(label) for label in labels)):
        raise argparse.ArgumentTypeError("expected a lowercase DNS hostname")
    return value


def port(value):
    try:
        number = int(value)
    except ValueError:
        number = 0
    if not 1 <= number <= 65535:
        raise argparse.ArgumentTypeError("expected a TCP port from 1 to 65535")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mint_hostname", type=hostname)
    parser.add_argument("relay_hostname", type=hostname)
    parser.add_argument("--certificate-root", default="/etc/letsencrypt/live")
    parser.add_argument("--allow", type=ip_network, action="append", required=True,
                        help="CAS or stock-device source address or CIDR, repeatable")
    parser.add_argument("--listen-ip", type=ip_address, action="append",
                        help="staging TLS listener address, repeatable; default is 127.0.0.1")
    parser.add_argument("--tls-port", type=port, default=443)
    parser.add_argument("--mint-port", type=port, default=9490)
    parser.add_argument("--relay-port", type=port, default=9482)
    args = parser.parse_args()
    if args.mint_hostname == args.relay_hostname:
        parser.error("mint and relay need distinct hostnames")
    if len({args.tls_port, args.mint_port, args.relay_port}) != 3:
        parser.error("TLS, mint, and relay need distinct ports")
    if any(network.prefixlen == 0 for network in args.allow):
        parser.error("use the authorized staging source addresses or networks")
    certs = args.certificate_root.rstrip("/")
    if not re.fullmatch(r"/[A-Za-z0-9_./-]+", certs) or ".." in Path(certs).parts:
        parser.error("expected an absolute certificate directory path")
    listeners = []
    for address in dict.fromkeys(args.listen_ip or [ip_address("127.0.0.1")]):
        host = f"[{address}]" if isinstance(address, IPv6Address) else str(address)
        listeners.append(f"listen {host}:{args.tls_port} ssl;")
    allowed_sources = [f"allow {network};" for network in dict.fromkeys(args.allow)]
    substitutions = {
        "@LISTEN@": "\n    ".join(listeners),
        "@ALLOW@": "\n    ".join(allowed_sources),
        "@MINT@": args.mint_hostname,
        "@RELAY@": args.relay_hostname,
        "@CERT_ROOT@": certs,
        "@MINT_PORT@": str(args.mint_port),
        "@RELAY_PORT@": str(args.relay_port),
    }
    template = Path(__file__).with_name("wallet-staging-vhosts.conf.in").read_text()
    for marker, value in substitutions.items():
        template = template.replace(marker, value)
    print(template, end="")


if __name__ == "__main__":
    main()
