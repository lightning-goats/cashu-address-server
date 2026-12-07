# Rehearsal release notes and verification

The bundle includes the browser dependencies' attribution and license notices
under `web/vendor`. [Browser provenance](../web/vendor/ORIGINS.md)

`dependencies.json` lists the packages Cargo reported while building the
bundled executable. It records package identity, license, artifact kind and
enabled features. It includes build dependencies and procedural macros and
excludes packages present only in the lockfile. The inventory covers Cargo's
build, while `elf.txt` records the binary's linkage checks. Keep both files
with the checksummed bundle. [Cargo build messages](https://doc.rust-lang.org/cargo/reference/external-tools.html#artifact-messages)

This pre-release packages the native executable, ordered migrations, systemd
templates, scoped PostgreSQL roles, the ingress manifest renderer, and operator
documentation. It includes the personal payment flow, recipient-locked proof
delivery, signed zap receipts, opt-in payment pages, and the owner recovery
inbox. Membership purchases and paid alias activation remain pending.

The selected target is `x86_64-unknown-linux-musl` for isolated rehearsal.
Confirm lg1's architecture and runtime before installing this build. The
binary is checked for a static ELF linkage and reports its full source commit.
The bundle carries dependency versions and hashes for every file. The
release page records the reviewed source, verification files and test results.
Production rollout requires its own authorization and host evidence.

## Build on HOME

Use the pinned Rust toolchain from `rust-toolchain.toml`. Install its
`x86_64-unknown-linux-musl` target. Place the three pinned amd64 musl packages
named in `tools/release/musl-wrapper.sh` in a private build directory and
prepare a relocatable linker. This requires no host package changes.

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

Obtain the release identifier, full reviewed SHA and expected signer
fingerprint through the established handoff. Download the exact archive,
SHA-256 file and detached signature from that release. Verify the signature
against the previously verified release key before extracting.

```sh
gpg --verify ARTIFACT.tar.gz.sha256.asc ARTIFACT.tar.gz.sha256
sha256sum --strict --check ARTIFACT.tar.gz.sha256
tar -xzf ARTIFACT.tar.gz -C /path/to/empty/staging-directory
cd /path/to/empty/staging-directory/ARTIFACT
sha256sum --strict --check SHA256SUMS
./cashu-address-server version
```

Compare the self-reported SHA and `build.json` with the handoff. Stage with
the [native runbook](native-staging.md). The archive requires no runtime
libraries from the HOME OS. PostgreSQL and Nginx remain separately managed
host packages. Verify platform compatibility, staffing and disk headroom
with the lg1 owner.

For upgrades apply numeric migrations in their tracked order and record
`_sqlx_migrations` after execution. This first rehearsal artifact has no
prior production version. A binary rollback requires a tested compatible
schema and must preserve original claims, proof material and pending work.
Use disposable restore tests and the admission pause before staging changes.

A GitHub pre-release asset has no configured automatic expiry. Keep its
signature and checksum with the authorized handoff. A replacement build
requires a new identifier and new verification record.
