#!/usr/bin/env bash
# Construct an immutable rehearsal bundle from a full Git commit.
set -euo pipefail
revision=${1:?Pass the full 40-character Git commit}
out=$(realpath -m "${2:?Pass an output directory}")
target=${CAS_RELEASE_TARGET:-x86_64-unknown-linux-musl}
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
[[ "$(git show -s --format=%H "$revision")" == "$revision" ]]
case "$target" in
    x86_64-unknown-linux-musl)
        : "${CAS_MUSL_CC:?Pass the verified musl compiler wrapper path}"
        export CC_x86_64_unknown_linux_musl="$CAS_MUSL_CC"
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$CAS_MUSL_CC"
        ;;
    *) echo "Unsupported rehearsal target" >&2; exit 2 ;;
esac

mkdir -p "$out"
name="cashu-address-server-${revision:0:12}-$target"
[[ ! -e "$out/$name.tar.gz" && ! -e "$out/$name.tar.gz.sha256" ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
source="$work/source"
bundle="$work/$name"
mkdir "$source" "$bundle"
git archive "$revision" | tar -xf - -C "$source"
export LC_ALL=C TZ=UTC CARGO_INCREMENTAL=0
export SOURCE_DATE_EPOCH
SOURCE_DATE_EPOCH=$(git show -s --format=%ct "$revision")
export CAS_SOURCE_REVISION="$revision"
export RUSTFLAGS="--remap-path-prefix=$source=/cas-source --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo-cache"
(
    cd "$source"
    export CARGO_TARGET_DIR="${CAS_RELEASE_BUILD_CACHE:-$work/build}"
    cargo build --release --locked --target "$target" --bin cashu-address-server \
        --message-format=json-render-diagnostics > "$work/cargo-build.jsonl"
    install -m 0755 "$CARGO_TARGET_DIR/$target/release/cashu-address-server" "$bundle/cashu-address-server"
    cargo metadata --locked --format-version=1 --filter-platform "$target" --filter-platform host-tuple |
        python3 "$source/tools/release/dependencies.py" "$work/cargo-build.jsonl" > "$bundle/dependencies.json"
    rustc --version --verbose > "$bundle/rust-toolchain.txt"
    "$CAS_MUSL_CC" --version > "$bundle/c-compiler.txt"
    cp -r -- Cargo.lock LICENSE README.md rust-toolchain.toml migrations deploy docs "$bundle/"
    mkdir -p "$bundle/web/vendor"
    cp -- web/vendor/{ORIGINS.md,jsQR.LICENSE,qrcode.LICENSE} "$bundle/web/vendor/"
    install -Dm0755 "$source/tools/postgres/pitr.py" "$bundle/tools/postgres/pitr.py"
    install -Dm0755 "$source/tools/postgres/guest-history.py" "$bundle/tools/postgres/guest-history.py"
    install -Dm0644 "$source/tools/private-tls/probe-mint.py" "$bundle/tools/private-tls/probe-mint.py"
    install -Dm0755 "$source/tools/recovery/open-export.mjs" "$bundle/tools/recovery/open-export.mjs"
    install -Dm0644 "$source/tools/ingress/manifest.json" "$bundle/tools/ingress/manifest.json"
)
file "$bundle/cashu-address-server" | sed 's@^[^:]*:@cashu-address-server:@' > "$bundle/elf.txt"
readelf -lW "$bundle/cashu-address-server" >> "$bundle/elf.txt"
readelf -dW "$bundle/cashu-address-server" >> "$bundle/elf.txt"
if grep -Eq 'INTERP|\(NEEDED\)' "$bundle/elf.txt"; then
    echo "The rehearsal binary unexpectedly depends on a dynamic loader or shared library" >&2
    exit 1
fi
"$bundle/cashu-address-server" version | grep -Fx "cashu-address-server 0.1.0 $revision"
python3 - "$revision" "$target" "$SOURCE_DATE_EPOCH" >"$bundle/build.json" <<'PY'
import json
import sys

git_sha, target, source_epoch = sys.argv[1:]
print(json.dumps({
    "git_sha": git_sha,
    "target": target,
    "source_date_epoch": int(source_epoch),
    "deployment_class": "isolated-rehearsal",
    "postgres_test_version": 16,
}, indent=2, sort_keys=True))
PY
(
    cd "$bundle"
    find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
tar -C "$work" --sort=name --format=gnu --mtime="@$SOURCE_DATE_EPOCH" \
    --owner=0 --group=0 --numeric-owner -cf - "$name" | gzip -n > "$out/$name.tar.gz"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
printf '%s\n' "$out/$name.tar.gz"
