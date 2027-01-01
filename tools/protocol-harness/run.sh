#!/usr/bin/env bash
set -euo pipefail

mode=
guest=0
case "${1:-}" in
  --guest-recovery)
    guest=1
    shift
    ;;
  --attended|--attended-smoke|--attended-cas|--attended-cas-smoke)
    mode=$1
    shift
    ;;
esac

goats=${1:?Pass the pinned Lightning Goats reference checkout}
nutshell=${2:?Pass the patched, disposable Nutshell reference checkout}
fixture_arg=${3:-}
if [[ "$guest" == 1 && -z "$fixture_arg" ]]; then
    echo 'Guest recovery requires a PostgreSQL bin directory.' >&2
    exit 2
fi
goats=$(realpath -- "$goats")
nutshell=$(realpath -- "$nutshell")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
reserve="$goats/deploy/breez-reserve"
project=$(realpath -- "$here/../..")
target=$(cargo metadata --manifest-path "$project/Cargo.toml" --locked --no-deps --format-version=1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
fixture="$target/debug/examples/issuance_fixture"

[[ "$(git -C "$goats" rev-parse HEAD)" == 31fc04ef0462062fedd65c3d5b9c7cf8d01999f6 ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
git -C "$nutshell" apply --reverse --check "$reserve/mint/nutshell.patch" "$reserve/mint/runtime-deps.patch"

support=$(mktemp -d)
trap 'rm -rf -- "$support"' EXIT
cp -a -- "$nutshell/cashu" "$support/"
install -m 0644 "$reserve/mint/adapter.py" "$support/cashu/lightning/goats_reserve.py"
install -m 0644 "$reserve/mint/"{goats_watchdog,goats_fee_conversion}.py "$support/cashu/lightning/"
install -m 0644 "$reserve/mint/lg_mint.py" "$reserve/collector/operator_proofs.py" \
    "$reserve/collector/operator_wrap.cjs" "$goats/web/vendor/nostr.bundle.js" "$support/"

if [[ "$mode" == --attended-cas || "$mode" == --attended-cas-smoke ]]; then
    binary="$target/debug/cashu-address-server"
    if [[ "$mode" == --attended-cas-smoke && -n "${CAS_TEST_CAS_BINARY:-}" ]]; then
        binary=$(realpath -- "$CAS_TEST_CAS_BINARY")
        [[ -f "$binary" && -x "$binary" ]]
    else
        cargo build --manifest-path "$project/Cargo.toml" --locked --bin cashu-address-server
    fi
    env -i PATH="$PATH" HOME="$support" PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
        "$nutshell/.venv/bin/python" -B "$here/attended_cas.py" "$support" "$binary" "$mode" "${@:3}"
    exit
fi

if [[ -n "$mode" ]]; then
    wallet_port=${fixture_arg:-0}
    if [[ ! "$wallet_port" =~ ^[0-9]{1,5}$ ]] || (( 10#$wallet_port > 65535 )); then
        echo 'Expected a loopback port from 0 to 65535.' >&2
        exit 2
    fi
    cargo build --manifest-path "$project/Cargo.toml" --locked --bin cashu-address-server
    if [[ "$mode" == --attended-smoke ]]; then
        cargo build --manifest-path "$project/Cargo.toml" --locked --example issuance_fixture
    fi
    env -i PATH="$PATH" HOME="$support" PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
        CAS_TEST_ISSUANCE_FIXTURE="$fixture" \
        "$nutshell/.venv/bin/python" -B "$here/attended_mint.py" "$support" "$target/debug/cashu-address-server" "$wallet_port" "$mode"
    exit
fi

cargo build --manifest-path "$project/Cargo.toml" --locked --example issuance_fixture
pg_bin=$fixture_arg
if [[ -n "$pg_bin" ]]; then
    cargo build --manifest-path "$project/Cargo.toml" --locked --example staging_zap
    test_binary=$(cargo test --manifest-path "$project/Cargo.toml" --locked --test native_mint \
        --no-run --message-format=json | python3 -c '
import json, sys
artifacts = [json.loads(line) for line in sys.stdin]
print(next(item["executable"] for item in artifacts
           if item.get("target", {}).get("name") == "native_mint" and item.get("executable")))
')
    env -i PATH="$PATH" HOME="$support" PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
        CAS_TEST_ISSUANCE_FIXTURE="$fixture" \
        CAS_TEST_ZAP_OBSERVER="$target/debug/examples/staging_zap" \
        CAS_TEST_GUEST_RECOVERY="$guest" \
        CAS_CHROMIUM="${CAS_CHROMIUM:-}" \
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
