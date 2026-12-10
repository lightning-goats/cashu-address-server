# Dependency audit and release notices

OSV-Scanner 2.7.1 reviewed the locks and fixture inventory on 2026-12-07 UTC.
The CAS revision was `1ed4262e69e95259edf265a49808e2be5be98ac9`. The
scanner was verified against the official release asset digest. Advisory results
describe the database at scan time. Repeat the audit for the selected release
revision and inspect the actual candidate's package inventory and target.
The release bundle records the packages and features from the successful
Cargo build in `dependencies.json`. [Rehearsal release evidence](rehearsal-release.md)

## Native application

OSV reported three packages among 302 entries in `Cargo.lock`. Its SHA-256 was
`dd195a7844068ce0b562b75111c7615ba1cae0b4d61f34e7fff4c2126106fa5e`.
All three are outside the default x86-64 musl application's resolved normal
and build dependency graph.

| Locked package | Dependency source and disposition |
| --- | --- |
| `libsqlite3-sys 0.30.1` | Comes through SQLx's optional SQLite driver. CAS enables PostgreSQL with SQLx defaults disabled, so the reviewed native graph omits this package. Recheck if any SQLite feature is enabled. [RUSTSEC-2026-0459](https://rustsec.org/advisories/RUSTSEC-2026-0459.html) |
| `rsa 0.9.10` | Comes through SQLx's optional MySQL driver. The reviewed native graph omits this driver and the crate. Recheck if MySQL is enabled or the TLS configuration introduces a separate RSA implementation. [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html) |
| `instant 0.1.13` | Nostr 0.44.7 declares this dependency for WebAssembly. RustSec lists it as unmaintained. The browser uses local JavaScript and the reviewed backend target is native Linux. [RUSTSEC-2024-0384](https://rustsec.org/advisories/RUSTSEC-2024-0384.html) |

Reproduce the lockfile scan and target dependency check with the approved
scanner and the release feature set. A different target or feature set requires
its own resolution check.

On 2026-12-10, OSV matched those optional packages again and reported three
advisories for the compiled `serde_json` 1.0.151. The guided setup release pins
1.0.157, which covers all three published fixes. Verify the version in the
archive's compiled inventory when promoting an artifact. Review all running
CAS process pins, including claimant and delivery workers, during rollout.
[RawValue validation](https://rustsec.org/advisories/RUSTSEC-2026-0649.html) ·
[JSON stack depth](https://rustsec.org/advisories/RUSTSEC-2026-0650.html) ·
[Map key UTF-8](https://rustsec.org/advisories/RUSTSEC-2026-0659.html)

```sh
osv-scanner scan source --lockfile Cargo.lock --format json
for package in libsqlite3-sys rsa instant; do
  cargo tree --locked --target x86_64-unknown-linux-musl --edges normal,build --invert "$package"
done
```

## Test fixtures

- The patched Nutshell lock includes 114 packages. It produced advisory matches
  for `cryptography`, `filelock`, `pytest` and `virtualenv`. None of the
  four appeared in the 63-package inventory of the locally installed Python
  3.11.14 main environment. The inventory contained `pip 25.1.1`,
  which OSV flagged. This copy was tooling in the disposable local
  environment. The hosted runner log separately records pip 26.3 before it
  installed Poetry. Recheck the Python environment used for each rehearsal.
  HOME's actual mint package inventory and security decisions belong to its
  operator. [Hosted fixture bootstrap](https://github.com/lightning-goats/cashu-address-server/actions/runs/47743965661/job/146381398864)
- The NDK interoperability fixture's `package-lock.json` had 91 scanned entries
  and zero OSV matches. Its SHA-256 was
  `1689976308948ee3cdb5c05fc544d5124a5e69678e6dc541a51295ffc5d1c7bb`.
  The NDK fixture is outside the release executable and browser assets.

The patched Nutshell lock SHA-256 was
`effedf14f87f2238172f3b2251ef515075c9ff927f9edcf3ca7cc437e044742c`.
It comes from Nutshell `3ab0137b0c6b214cecc2f883be606a668ae74e60` plus
the runtime patch in Lightning Goats
`4c49683ca6365410a7d060e4f54a809577d525c3`. The local resolved Python
inventory SHA-256 was
`37fd702a7af82f18257b170f3429bc0c3275c72e62d88f3861db002c2441700b`.

## Browser distribution

Both bundled JavaScript files match the pinned upstream npm archive bytes.
The repository includes the corresponding qrcode-generator MIT and jsQR
Apache 2.0 license notices. The native release script copies those notices
along with provenance into the bundle's hashed file list.
[Browser origins](../web/vendor/ORIGINS.md)
