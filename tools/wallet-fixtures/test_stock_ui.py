"""Verify the stock wallet observer using synthetic accessibility trees."""

import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

from stock_ui import HOME, PACKAGE, observe, wallet_snapshot


def view(*labels, home=True, package=PACKAGE):
    root = ET.Element("hierarchy")
    wallet = ET.SubElement(root, "node", {
        "package": package, "resource-id": HOME if home else "cashu.screen.settings",
    })
    for label in labels:
        ET.SubElement(wallet, "node", {"package": package, "content-desc": label})
    return root


ZERO = view("Balance: 0 sat")
ONE = view("Balance: 14 sat", "Ecash received, Incoming, Completed, +14 sat, Now")
TWO = view("Balance: 28 sats", "Ecash received, Incoming, Completed, +₿14, Now",
           "Ecash received, Incoming, Completed, +₿14, Now")


class StockWalletObservation(unittest.TestCase):
    def test_requires_wallet_home_and_unambiguous_sat_balance(self):
        self.assertEqual(wallet_snapshot(ZERO), (0, []))
        self.assertIsNone(wallet_snapshot(view("Balance: 0 sat", home=False)))
        self.assertIsNone(wallet_snapshot(view("Balance: 0 sat", package="example.app")))
        self.assertIsNone(wallet_snapshot(view("Balance: 0 sat", "Balance: 14 sat")))
        self.assertIsNone(wallet_snapshot(view("Balance: $0.00")))

    def test_counts_distinct_visible_rows_even_at_equal_net_amounts(self):
        self.assertEqual(wallet_snapshot(TWO), (28, [14, 14]))
        self.assertEqual(wallet_snapshot(view(
            "Balance: ₿1,234. Tap to make $1.23 primary.",
            "Ecash received, Incoming, Completed, +1,234 sat, 1 minute ago",
            "Ecash to claim, Incoming, Pending, 14 sat, Now",
            "Lightning received, Incoming, Completed, +14 sat, Now",
        )), (1234, [1234]))
        with self.assertRaisesRegex(RuntimeError, "did not display a sat amount"):
            wallet_snapshot(view("Balance: 14 sat", "Ecash received, Incoming, Completed, +$0.01"))

    def test_receipt_requires_both_rows_and_the_total(self):
        observations = iter((ZERO, ONE, view("Balance: 28 sats"), TWO))
        with patch("stock_ui.time.sleep"):
            self.assertEqual(observe("receipt", [14, 14], 10, 0, lambda: next(observations)),
                             (28, [14, 14]))
        with self.assertRaisesRegex(RuntimeError, "unexpected balance"):
            observe("receipt", [14, 14], 10, 0, lambda: view("Balance: 42 sats"))

    def test_replay_requires_continuous_observations_of_the_expected_wallet(self):
        clock = [0]

        def sleep(seconds):
            clock[0] += seconds

        with (
            patch("stock_ui.time.monotonic", lambda: clock[0]),
            patch("stock_ui.time.sleep", sleep),
        ):
            self.assertEqual(observe("replay", [14, 14], 2, 1, lambda: TWO), (28, [14, 14]))
            self.assertGreaterEqual(clock[0], 1)
            observations = iter((TWO, ONE))
            with self.assertRaisesRegex(RuntimeError, "replay window"):
                observe("replay", [14, 14], 2, 1, lambda: next(observations))


if __name__ == "__main__":
    unittest.main()
