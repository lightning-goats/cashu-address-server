"""Read balance and completed ecash receipts from a disposable stock Android wallet."""

import argparse
from collections import Counter
from datetime import datetime, timezone
import json
import re
import subprocess
import time
import xml.etree.ElementTree as ET


PACKAGE = "com.cashu.me"
HOME = "cashu.screen.wallet"
SAT_NUMBER = r"(?:[0-9]+|[1-9][0-9]{0,2}(?:,[0-9]{3})+)"
SAT_AMOUNT = rf"(?:₿(?P<symbol>{SAT_NUMBER})|(?P<word>{SAT_NUMBER}) sats?)"
BALANCE = re.compile(rf"Balance: {SAT_AMOUNT}(?:\. Tap to make .+ primary\.)?")
RECEIPT = re.compile(rf"Ecash received, Incoming, Completed, \+{SAT_AMOUNT}(?:, .+)?")


def adb(*args, serial=None):
    command = ["adb"]
    if serial is not None:
        command.extend(["-s", serial])
    return subprocess.run([*command, *args], check=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=30).stdout


def dump_view(serial=None):
    path = adb("shell", "mktemp", "/data/local/tmp/cas-wallet-view.XXXXXX",
               serial=serial).decode("ascii").strip()
    if not re.fullmatch(r"/data/local/tmp/cas-wallet-view\.[A-Za-z0-9]+", path):
        raise RuntimeError("Android did not allocate a temporary UI file")
    try:
        adb("shell", "uiautomator", "dump", path, serial=serial)
        return ET.fromstring(adb("exec-out", "cat", path, serial=serial))
    finally:
        adb("shell", "rm", "-f", path, serial=serial)


def sats(match):
    return int((match["symbol"] or match["word"]).replace(",", ""))


def wallet_snapshot(view):
    nodes = [node for node in view.iter("node") if node.get("package") == PACKAGE]
    if not any(node.get("resource-id", "").rsplit("/", 1)[-1] == HOME for node in nodes):
        return None
    balances = set()
    credits = []
    for node in nodes:
        label = node.get("content-desc", "")
        balance = BALANCE.fullmatch(label)
        if balance:
            balances.add(sats(balance))
        receipt = RECEIPT.fullmatch(label)
        if receipt:
            credits.append(sats(receipt))
        elif label.startswith("Ecash received, Incoming, Completed,"):
            raise RuntimeError("A completed ecash receipt did not display a sat amount")
    if len(balances) != 1:
        return None
    return balances.pop(), sorted(credits)


def observe(phase, credits, timeout, stable_for, read_view):
    expected = sum(credits), sorted(credits)
    deadline = time.monotonic() + timeout
    matched_since = None
    while time.monotonic() < deadline:
        current = wallet_snapshot(read_view())
        now = time.monotonic()
        if current == expected:
            if matched_since is None:
                matched_since = now
            if now - matched_since >= stable_for and now <= deadline:
                return current
        else:
            if phase == "replay":
                raise RuntimeError("The replay window lost sight of the expected wallet balance and receipts")
            if current is not None:
                balance, rows = current
                if balance > expected[0] or Counter(rows) - Counter(credits):
                    raise RuntimeError("The wallet displayed an unexpected balance or completed credit")
            matched_since = None
        time.sleep(0.5)
    raise RuntimeError("The expected wallet balance and completed credits were not observed before timeout")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("baseline", "receipt", "replay"))
    parser.add_argument("--serial", required=True, help="ADB serial of the disposable device")
    parser.add_argument("--net", type=int, nargs="+", default=[], help="expected net sats per payment")
    args = parser.parse_args()
    if args.phase == "baseline" and args.net:
        parser.error("baseline requires a fresh wallet with zero balance")
    if args.phase != "baseline" and (not 1 <= len(args.net) <= 3 or any(x <= 0 for x in args.net)):
        parser.error("receipt and replay need one to three positive net sat amounts")
    try:
        package = adb("shell", "dumpsys", "package", PACKAGE, serial=args.serial)
        if not re.search(rb"(?m)^\s*versionName=1\.0\.2\s*$", package):
            raise RuntimeError("The selected device does not report Cashu Wallet v1.0.2")
        balance, credits = observe(args.phase, args.net, 90, 30 if args.phase == "replay" else 0,
                                   lambda: dump_view(args.serial))
    except (OSError, ValueError, RuntimeError, ET.ParseError, subprocess.SubprocessError):
        parser.exit(1, f"Unable to verify {args.phase} on the stock wallet home screen.\n")
    print(json.dumps({
        "phase": args.phase, "wallet_version": "1.0.2", "balance_sat": balance,
        "completed_ecash_credits_sat": credits, "observed_at": datetime.now(timezone.utc).isoformat(),
    }, sort_keys=True))


if __name__ == "__main__":
    main()
