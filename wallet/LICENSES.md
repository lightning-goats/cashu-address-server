# Wallet dependency notices

The build includes cashu-ts 3.7.2 (MIT or Apache-2.0), noble curves and
hashes (MIT), scure base, bip32 and bip39 (MIT), and nostr-tools 2.26.1
(Unlicense). See the npm lockfile for exact transitive versions and
integrity hashes. The build emits the license texts and esbuild's linked
notices alongside the bundle. esbuild is build tooling (MIT).

QR encoding uses the pinned QR Code Generator and QR reading uses the pinned
jsQR from the CAS browser assets. The build includes their original licenses.
