# Rehearsal release notes and verification

The bundle includes the browser dependencies' attribution and license notices
under `web/vendor`. [Browser provenance](../web/vendor/ORIGINS.md)

`dependencies.json` lists the packages Cargo reported while building the
bundled executable. It records package identity, license, artifact kind and
enabled features. It includes build dependencies and procedural macros and
excludes packages present only in the lockfile. The inventory covers Cargo's
build, while `elf.txt` records the binary's linkage checks. Keep both files
with the checksummed bundle. [Cargo build messages](https://doc.rust-lang.org/cargo/reference/external-tools.html#artifact-messages)

The rehearsal bundle packages the native executable, ordered migrations, systemd
templates, scoped PostgreSQL roles, the ingress manifest renderer, and operator
documentation. It includes the personal payment flow, recipient-locked proof
delivery, signed zap receipts, opt-in payment pages, and the owner recovery
inbox. The source also contains the optional Member, Creator and Organization
flows. The packaged environment templates disable those features by default.
Enabling paid terms requires a provisioned merchant and an acceptance run
for both rails. Verify the other integration gates listed in the feature guides.
[Member](membership.md) · [Creator](creator.md) · [Organization](organization.md)

The selected target is `x86_64-unknown-linux-musl` for isolated rehearsal.
Confirm lg1's architecture and runtime before installing this build. The
binary is checked for a static ELF linkage and reports its full source commit.
The bundle carries dependency versions and hashes for every file. The
release page records the reviewed source, verification files and test results.
Production rollout requires its own authorization and host evidence.

## Build on HOME

Use the pinned Rust toolchain from `rust-toolchain.toml`. Install its
`x86_64-unknown-linux-musl` target. Use the Ubuntu 26.10 amd64 packages
`musl`, `musl-dev` and `musl-tools`, all at `1.2.6-1`. Check the
[signed archive index](https://archive.ubuntu.com/ubuntu/dists/stonking/InRelease)
and the corresponding universe binary-amd64 package hashes. Place the three
files in a private build directory. The wrapper checks the exact SHA-256
pins before extracting anything. It requires `dpkg-deb` and a native
`x86_64-linux-gnu-gcc` and installs no system packages.

```sh
tools/release/musl-wrapper.sh /path/to/debs /path/to/new-musl-prefix
CAS_MUSL_CC=/path/to/new-musl-prefix/musl-gcc \
  tools/release/build.sh REVIEWED_FULL_GIT_SHA /path/to/output
```

Build from a clean export of the identified commit. Timestamp normalization,
pinned inputs, path remapping and a deterministic archive allow a second build
to be compared byte for byte with the first. The same build environment,
including compiler and package hashes, is part of the reproducibility record.

## Verify on the receiving host

Obtain the release identifier, full reviewed SHA, target and primary signer
fingerprint through the established handoff. Download the exact archive,
SHA-256 file and detached signature from that release. Keep the three files
together and use the verifier from a reviewed source checkout. The verifier
requires Python 3.11 or newer and `gpgv`. Supply a keyring containing the
independently verified public release key.

```sh
python3 tools/release/verify.py /path/to/ARTIFACT.tar.gz \
  --keyring /path/to/verified-release-key.gpg \
  --revision REVIEWED_FULL_GIT_SHA --target x86_64-unknown-linux-musl \
  --fingerprint EXPECTED_UPPERCASE_PRIMARY_FINGERPRINT
```

The verifier checks the signature, archive digest, build metadata and
per-file checksums without extracting files or running the executable. Record
the verified commit, target, fingerprint and archive SHA-256 from its JSON
output. After successful verification, use the same archive to stage:

```sh
tar -xzf /path/to/ARTIFACT.tar.gz -C /path/to/empty/staging-directory
cd /path/to/empty/staging-directory/ARTIFACT
sha256sum --strict --check SHA256SUMS
./cashu-address-server version
```

Compare the self-reported SHA and `build.json` with the handoff. Stage with
the [native runbook](native-staging.md). The archive requires no runtime
libraries from the HOME OS. PostgreSQL and Nginx remain separately managed
host packages. Verify platform compatibility, staffing and disk headroom
with the lg1 owner.

On HOME, test the unpacked binary against an isolated PostgreSQL installation
using the [pinned disposable mint inputs](protocol-tests.md#reproduce).

```sh
CAS_TEST_CAS_BINARY=/path/to/verified/cashu-address-server \
  tools/protocol-harness/run.sh --attended-cas-smoke \
  /path/to/pinned-goats /path/to/pinned-nutshell /path/to/postgres/bin
```

The smoke test exercises signed enrollment, the public profile, and two
simulated payments through the binary. It verifies the web, claimant and
inbox session counts with a one-connection ceiling per process.

For upgrades compare the packaged migrations against the staging database's
`_sqlx_migrations` history, then use the explicit migration unit. Record the
resulting ordered history and checksums. Before staging an upgrade, identify
the previous artifact by full SHA and verify it against the migrated schema
in a disposable database with queued work. Keep admission paused during the
switch and preserve original claims, proof material and pending work. The
first rehearsal has no prior installed CAS binary. It can rehearse legacy
ingress restoration and queue drain. [Staging and rollback](native-staging.md)

Earlier preview binaries expect a settlement timestamp inside each encrypted
receipt handoff. New invoice-time handoffs take their timestamp from confirmed
settlement. Keep receipt admission paused and drain those obligations with a
compatible signer before a code rollback across this change.

A GitHub pre-release asset has no configured automatic expiry. Keep its
signature and checksum with the authorized handoff. A replacement build
requires a new identifier and new verification record.
