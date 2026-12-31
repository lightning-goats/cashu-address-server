# Wallet dependency notices

The build includes cashu-ts 4.15.0 (MIT or Apache-2.0), noble ciphers,
curves and hashes (MIT), scure base, bip32 and bip39 (MIT), and nostr-tools 2.27.0
(Unlicense). See the npm lockfile for exact transitive versions and
integrity hashes. The build emits the license texts and esbuild's linked
notices alongside the bundle. esbuild (MIT) builds the bundle. Playwright
(Apache-2.0) runs only in the browser test harness.

QR encoding uses the pinned QR Code Generator and QR reading uses the pinned
jsQR from the CAS browser assets. The build includes their original licenses.
