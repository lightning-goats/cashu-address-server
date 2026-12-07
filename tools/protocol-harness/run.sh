#!/usr/bin/env bash
set -euo pipefail

goats=${1:?Pass the pinned Lightning Goats reference checkout}
nutshell=${2:?Pass the patched, disposable Nutshell reference checkout}
pg_bin=${3:-}
goats=$(realpath -- "$goats")
nutshell=$(realpath -- "$nutshell")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
reserve="$goats/deploy/breez-reserve"
project=$(realpath -- "$here/../..")
cargo build --manifest-path "$project/Cargo.toml" --locked --example issuance_fixture
target=$(cargo metadata --manifest-path "$project/Cargo.toml" --locked --no-deps --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
fixture="$target/debug/examples/issuance_fixture"

[[ "$(git -C "$goats" rev-parse HEAD)" == 4c49683ca6365410a7d060e4f54a809577d525c3 ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
git -C "$nutshell" apply --reverse --check "$reserve/mint/nutshell.patch" "$reserve/mint/runtime-deps.patch"

support=$(mktemp -d)
trap 'rm -rf -- "$support"' EXIT
cp -a -- "$nutshell/cashu" "$support/"
install -m 0644 "$reserve/mint/adapter.py" "$support/cashu/lightning/goats_reserve.py"
install -m 0644 "$reserve/mint/"{goats_watchdog,goats_fee_conversion}.py "$support/cashu/lightning/"
install -m 0644 "$reserve/mint/lg_mint.py" "$reserve/collector/operator_proofs.py" \
    "$reserve/collector/operator_wrap.cjs" "$goats/web/vendor/nostr.bundle.js" "$support/"

if [[ -n "$pg_bin" ]]; then
    test_binary=$(cargo test --manifest-path "$project/Cargo.toml" --locked --test native_mint \
        --no-run --message-format=json | python3 -c '
import json, sys
artifacts = [json.loads(line) for line in sys.stdin]
print(next(item["executable"] for item in artifacts
           if item.get("target", {}).get("name") == "native_mint" and item.get("executable")))
')
    env -i PATH="$PATH" HOME="$support" PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
        CAS_TEST_ISSUANCE_FIXTURE="$fixture" \
        CAS_TEST_ANDROID_RECEIVE_CLASSPATH="${CAS_TEST_ANDROID_RECEIVE_CLASSPATH:-}" \
        CAS_TEST_STOCK_WALLET_REQUEST_FILE="${CAS_TEST_STOCK_WALLET_REQUEST_FILE:-}" \
        "$nutshell/.venv/bin/python" -B "$here/application_mint.py" "$support" "$test_binary" "$(realpath "$pg_bin")"
    exit
fi

# Exclude inherited mint and reserve settings. The whole run uses a disposable
# database, independently generated secrets, and local Unix sockets.
env -i PATH="$PATH" HOME="$support" PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
    CAS_TEST_NDK_NUTZAP="${CAS_TEST_NDK_NUTZAP:-}" \
    "$nutshell/.venv/bin/python" -B "$here/direct_issuance.py" "$support" "$fixture" \
    "$project/tests/fixtures/android-locked.txt"
