"""Check private mint identity and bearer enforcement using a read-only request."""

import argparse
from http.client import HTTPSConnection, HTTPException
import json
from pathlib import Path
import secrets
import ssl
from urllib.parse import urlsplit


KEYSET_PATH = "/private/cas/v1/keysets/active"
MAX_RESPONSE_BYTES = 128 * 1024
CLIENT_CERTIFICATE_ALERTS = {
    "TLSV13_ALERT_CERTIFICATE_REQUIRED",
    "SSLV3_ALERT_BAD_CERTIFICATE",
    "SSLV3_ALERT_CERTIFICATE_UNKNOWN",
    "TLSV1_ALERT_UNKNOWN_CA",
}


def tls_context(ca, identity):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=ca)
    if identity is not None:
        context.load_cert_chain(identity)
    return context


def probe(origin, context, token, *, inspect_keyset=False):
    connection = HTTPSConnection(origin.hostname, origin.port, context=context, timeout=5)
    try:
        connection.request("GET", KEYSET_PATH, headers={
            "Authorization": f"Bearer {token}", "Accept": "application/json",
        })
        with connection.getresponse() as response:
            if response.status != 200 or not inspect_keyset:
                return f"http_{response.status}"
            raw = response.read(MAX_RESPONSE_BYTES + 1)
            if len(raw) > MAX_RESPONSE_BYTES:
                return "invalid_keyset"
            keyset = json.loads(raw)
            if (
                isinstance(keyset, dict)
                and keyset.get("unit") == "sat"
                and isinstance(keyset.get("id"), str)
                and keyset["id"]
                and isinstance(keyset.get("keys"), dict)
                and keyset["keys"]
            ):
                return "keyset"
            return "invalid_keyset"
    except ssl.SSLCertVerificationError:
        return "server_certificate_invalid"
    except ssl.SSLError as error:
        return "client_certificate_rejected" if error.reason in CLIENT_CERTIFICATE_ALERTS else "tls_error"
    except ValueError:
        return "invalid_keyset"
    except (OSError, HTTPException):
        return "connection_error"
    finally:
        connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", required=True, help="Private mint HTTPS origin")
    parser.add_argument("--ca", required=True, type=Path, help="Pinned mint CA PEM")
    parser.add_argument("--claimant", required=True, type=Path, help="CAS claimant PEM certificate and key")
    parser.add_argument("--edge", required=True, type=Path, help="Ordinary edge PEM certificate and key")
    parser.add_argument("--token-file", required=True, type=Path, help="CAS claimant bearer file")
    args = parser.parse_args()
    try:
        origin = urlsplit(args.origin)
        if (
            origin.scheme != "https" or not origin.hostname or origin.username is not None
            or origin.path not in ("", "/") or origin.query or origin.fragment or origin.port == 0
        ):
            raise ValueError
    except ValueError:
        parser.error("use an HTTPS origin with a host and no credentials, path, query or fragment")
    try:
        token = args.token_file.read_text().strip()
        if not 32 <= len(token) <= 2048 or any(not 33 <= ord(char) <= 126 for char in token):
            raise ValueError
        claimant = tls_context(args.ca, args.claimant)
        edge = tls_context(args.ca, args.edge)
        anonymous = tls_context(args.ca, None)
    except (OSError, ValueError):
        parser.error("could not load or validate the local credential files")

    results = {"claimant": probe(origin, claimant, token, inspect_keyset=True)}
    passed = False
    if results["claimant"] == "keyset":
        results.update({
            "edge": probe(origin, edge, token),
            "no_client_certificate": probe(origin, anonymous, token),
            "wrong_bearer": probe(origin, claimant, secrets.token_hex(32)),
        })
        unauthorized = {"http_401", "http_403"}
        denied_identity = unauthorized | {"client_certificate_rejected"}
        passed = (
            results["edge"] in denied_identity
            and results["no_client_certificate"] in denied_identity
            and results["wrong_bearer"] in unauthorized
        )
    print(json.dumps({"passed": passed, "checks": results}, sort_keys=True))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
