# Browser dependencies

- qrcode-generator 1.4.4. MIT license. Copyright Kazuhiko Arase.
  See [qrcode.LICENSE](qrcode.LICENSE) from the [upstream js1.4.4 tag](https://github.com/kazuhikoarase/qrcode-generator/blob/js1.4.4/LICENSE).
  npm archive SHA-256
  `ab6ed47d378877441deae95972e07b2716c26545a735a23aa6b9d442b33026ed`.
- jsQR 1.4.0. Apache 2.0. The package license is included as
  [jsQR.LICENSE](jsQR.LICENSE). npm archive SHA-256
  `b5299b37917a1fe7a8cab9dd5cc6b8accf82663add80abe5bf7761a921cc6602`.

Both browser builds are served locally. QR encoding and decoding run on the
device. The application sends a decoded wallet request only after the user
asks to preview it. An exported token is never sent back for QR rendering.
