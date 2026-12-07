"""Read a locked receive QR from an unmodified Cashu Wallet APK."""

import json
from pathlib import Path
import re
import socket
import socketserver
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event, Thread
import time
import xml.etree.ElementTree as ET


PACKAGE = "com.cashu.me"
VIEW_PATH = "/data/local/tmp/cas-wallet-view.xml"
PINNED_RELAYS = ["wss://relay.damus.io", "wss://nos.lol", "wss://relay.primal.net"]


def adb(*args):
    return subprocess.run(["adb", *args], check=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=30).stdout


def wallet_nodes():
    adb("shell", "uiautomator", "dump", VIEW_PATH)
    return list(ET.fromstring(adb("exec-out", "cat", VIEW_PATH)).iter("node"))


def tap(*labels, scroll=False):
    for attempt in range(10):
        nodes = wallet_nodes()
        for label in labels:
            for node in nodes:
                if label not in (node.get("text"), node.get("content-desc")):
                    continue
                x1, y1, x2, y2 = map(int, re.findall(r"\d+", node.attrib["bounds"]))
                if x1 < x2 and y1 < y2 and node.get("enabled") == "true":
                    adb("shell", "input", "tap", str((x1 + x2) // 2), str((y1 + y2) // 2))
                    print(f"Selected {labels[0]}", flush=True)
                    return
        if scroll and attempt > 0:
            adb("shell", "input", "swipe", "540", "1540", "540", "630", "340")
        time.sleep(0.35)
    raise RuntimeError(f"Wallet did not display {labels[0]}")


def verify_qr(fixture):
    with TemporaryDirectory() as directory:
        image = Path(directory) / "request.png"
        for _ in range(10):
            image.write_bytes(adb("exec-out", "screencap", "-p"))
            result = subprocess.run(["zbarimg", "--quiet", "--raw", image],
                                    capture_output=True, text=True, timeout=10)
            if result.returncode == 0:
                break
            time.sleep(0.4)
        else:
            raise RuntimeError("Wallet did not render a readable payment QR")
    check = subprocess.run([fixture], input=json.dumps({
        "command": "direct_request",
        "request": result.stdout.strip(),
        "mint": "https://mint.example.com",
        "relays": PINNED_RELAYS,
    }), capture_output=True, text=True, timeout=10)
    if check.returncode != 0 or not isinstance(json.loads(check.stdout), str):
        raise RuntimeError("CAS rejected the released app's locked request")


def private_ca(directory):
    root = directory / "root.pem"
    leaf = directory / "mint.pem"
    key = directory / "mint.key"
    extensions = directory / "mint.cnf"
    extensions.write_text(
        "basicConstraints=critical,CA:FALSE\n"
        "extendedKeyUsage=serverAuth\n"
        "subjectAltName=IP:127.0.0.1\n"
    )
    for args in [
        ["req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
         "-subj", "/CN=CAS disposable test CA", "-addext", "basicConstraints=critical,CA:TRUE",
         "-keyout", directory / "root.key", "-out", root],
        ["req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
         "-keyout", key, "-out", directory / "mint.csr"],
        ["x509", "-req", "-in", directory / "mint.csr", "-CA", root,
         "-CAkey", directory / "root.key", "-CAcreateserial", "-days", "1",
         "-extfile", extensions, "-out", leaf],
    ]:
        subprocess.run(["openssl", *args], check=True, capture_output=True, timeout=10)
    return root, leaf, key


def verify_mint_tls():
    # Give the same server a positive control and an unmodified stock client.
    with TemporaryDirectory() as temporary:
        root, leaf, key = private_ca(Path(temporary))
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(leaf, key)
        rejected = Event()
        accepted = Event()
        alerts = []

        class MintProbe(socketserver.BaseRequestHandler):
            def handle(self):
                self.request.settimeout(8)
                try:
                    stream = tls.wrap_socket(self.request, server_side=True)
                except ssl.SSLError as error:
                    alerts.append(error.reason)
                    if error.reason in {
                        "TLSV1_ALERT_UNKNOWN_CA",
                        "SSLV3_ALERT_CERTIFICATE_UNKNOWN",
                        "SSLV3_ALERT_BAD_CERTIFICATE",
                    }:
                        rejected.set()
                    return
                with stream:
                    if stream.recv(4096).startswith(b"GET "):
                        accepted.set()
                        stream.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")

        with socketserver.ThreadingTCPServer(("127.0.0.1", 0), MintProbe) as server:
            port = server.server_address[1]
            worker = Thread(target=server.serve_forever, daemon=True)
            worker.start()
            remote = f"tcp:{port}"
            try:
                trust = ssl.create_default_context(cafile=root)
                with socket.create_connection(("127.0.0.1", port), timeout=5) as connection:
                    with trust.wrap_socket(connection, server_hostname="127.0.0.1") as client:
                        client.sendall(b"GET /v1/info HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
                        assert client.recv(1024).startswith(b"HTTP/1.1 200")
                assert accepted.is_set()
                accepted.clear()
                adb("reverse", remote, remote)
                adb("shell", "am", "force-stop", PACKAGE)
                adb("shell", "am", "start", "-W", "-n", f"{PACKAGE}/.App.MainActivity")
                tap("Mints")
                tap("Add mint")
                tap("Mint URL", "https://…")
                url = f"https://127.0.0.1:{port}"
                adb("shell", "input", "text", url)
                if not any(node.get("text") == url for node in wallet_nodes()):
                    raise RuntimeError("The disposable mint URL was not entered into the wallet field")
                if b"mInputShown=true" in adb("shell", "dumpsys", "input_method"):
                    adb("shell", "input", "keyevent", "KEYCODE_BACK")
                if not any(node.get("text") == url for node in wallet_nodes()):
                    raise RuntimeError("The mint form closed before the wallet submitted the URL")
                tap("Add mint")
                if not rejected.wait(15) or accepted.is_set():
                    raise RuntimeError(
                        f"Stock wallet TLS alerts were {alerts}. HTTP reached: {accepted.is_set()}"
                    )
            finally:
                adb("reverse", "--remove", remote)
                server.shutdown()
                worker.join(timeout=10)
    print("The stock wallet reached the HTTPS mint socket and rejected its private CA.", flush=True)


def main():
    apk, fixture = sys.argv[1:]
    adb("install", apk)
    adb("shell", "cmd", "connectivity", "airplane-mode", "enable")
    adb("shell", "svc", "wifi", "disable")
    adb("shell", "svc", "data", "disable")
    assert adb("shell", "settings", "get", "global", "airplane_mode_on").strip() == b"1"
    adb("shell", "wm", "size", "1080x1920")
    adb("shell", "wm", "density", "420")
    adb("shell", "am", "start", "-W", "-n", f"{PACKAGE}/.App.MainActivity")
    tap("Create Wallet")
    tap("Reveal seed phrase", "Tap to reveal")
    tap("Not acknowledged", "I've written down my seed phrase and stored it safely.")
    tap("I've Saved My Seed Phrase")
    tap("Skip for now")
    tap("Settings")
    tap("Locked Ecash", scroll=True)
    tap("Show QR")
    verify_qr(fixture)
    print("The unmodified Cashu Wallet v1.0.2 APK generated a locked receive QR accepted by CAS.")
    verify_mint_tls()


if __name__ == "__main__":
    main()
