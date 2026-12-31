# Browser dependencies

- qrcode-generator 2.0.4. MIT license. Copyright Kazuhiko Arase.
  See [qrcode.LICENSE](qrcode.LICENSE) from the [upstream js2.0.4 tag](https://github.com/kazuhikoarase/qrcode-generator/blob/js2.0.4/LICENSE).
  npm archive SHA-256
  `02e2e18a99a90b02dad940851f59b7c3c5fd1ab79cbdece8595cb06328878159`.
- jsQR 1.4.0. Apache 2.0. The package license is included as
  [jsQR.LICENSE](jsQR.LICENSE). npm archive SHA-256
  `b5299b37917a1fe7a8cab9dd5cc6b8accf82663add80abe5bf7761a921cc6602`.

Both browser builds are served locally. QR encoding and decoding run on the
device. The application sends a decoded wallet request only after the user
asks to preview it. An exported token is never sent back for QR rendering.
