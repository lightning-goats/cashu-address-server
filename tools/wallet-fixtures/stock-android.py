"""Read a locked receive QR from an unmodified Cashu Wallet APK."""

import json
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import xml.etree.ElementTree as ET


PACKAGE = "com.cashu.me"
VIEW_PATH = "/data/local/tmp/cas-wallet-view.xml"
PINNED_RELAYS = ["wss://relay.damus.io", "wss://nos.lol", "wss://relay.primal.net"]


def adb(*args):
    return subprocess.run(["adb", *args], check=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=30).stdout


def tap(*labels, scroll=False):
    for attempt in range(10):
        adb("shell", "uiautomator", "dump", VIEW_PATH)
        view = ET.fromstring(adb("exec-out", "cat", VIEW_PATH))
        for label in labels:
            for node in view.iter("node"):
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
    return result.stdout.strip()


def main():
    apk, fixture, output = sys.argv[1:]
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
    request = verify_qr(fixture)
    path = Path(output)
    path.touch(mode=0o600, exist_ok=False)
    path.write_text(request)
    print("The unmodified Cashu Wallet v1.0.2 APK generated a locked receive QR accepted by CAS.")


if __name__ == "__main__":
    main()
