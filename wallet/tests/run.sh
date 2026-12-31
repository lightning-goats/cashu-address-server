#!/usr/bin/env bash
# Disposable Browser -> signed CAS inbox -> Nutshell recovery test.
set -euo pipefail
umask 077
: "${CAS_PLAYWRIGHT_MODULE:?Provide an installed Playwright module}"
goats=$(realpath "${1:?Pinned Lightning Goats checkout}")
nutshell=$(realpath "${2:?Pinned patched Nutshell checkout}")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
project=$(realpath "$here/../..")
reserve="$goats/deploy/breez-reserve"
[[ "$(git -C "$goats" rev-parse HEAD)" == 31fc04ef0462062fedd65c3d5b9c7cf8d01999f6 ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
git -C "$nutshell" apply --reverse --check "$reserve/mint/nutshell.patch" "$reserve/mint/runtime-deps.patch"
export CARGO_BUILD_JOBS=3 CARGO_NET_OFFLINE=true
cd "$project"
cargo build --locked --example manual_wallet_fixture_inbox
target=$(cargo metadata --locked --format-version=1 --no-deps |
    python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')
binary=${CAS_WALLET_TEST_BINARY:-"$target/debug/cashu-address-server"}
if [[ -z "${CAS_WALLET_TEST_BINARY:-}" ]]; then cargo build --locked --bin cashu-address-server; fi
[[ -x "$binary" && -x "$target/debug/examples/manual_wallet_fixture_inbox" ]]

root=$(mktemp -d "${TMPDIR:-/tmp}/cas-manual-wallet-test.XXXXXX")
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/support"
support="$root/support"
cp -a -- "$nutshell/cashu" "$support/"
install -m 0644 "$reserve/mint/adapter.py" "$support/cashu/lightning/goats_reserve.py"
install -m 0644 "$reserve/mint/"{goats_watchdog,goats_fee_conversion}.py "$support/cashu/lightning/"
install -m 0644 "$reserve/mint/lg_mint.py" "$reserve/collector/operator_proofs.py" \
    "$reserve/collector/operator_wrap.cjs" "$goats/web/vendor/nostr.bundle.js" "$support/"

issuer_runtime=""
if [[ -n "${CAS_WALLET_TEST_MELT_FAULT:-}" || "${CAS_WALLET_TEST_DIRECT:-no}" == yes || "${CAS_WALLET_TEST_DELIVERY_FENCE:-no}" == yes || \
    "${CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL:-no}" == yes ]]; then
    issuer_archive=$(realpath "${CAS_WALLET_TEST_ISSUER_ARCHIVE:?Provide the approved exact 7994 HOME issuer archive}")
    printf 'b25de819fb70d886e414c4403bc06634474515fa9b6194e9c903fcdcd1a657f6  %s\n' "$issuer_archive" | sha256sum -c -
    issuer_runtime="$root/exact-issuer"
    mkdir "$issuer_runtime"
    tar --no-same-owner -xf "$issuer_archive" -C "$issuer_runtime"
fi

cd "$project/wallet"
owner=$(node --input-type=module -e 'import {getPublicKey} from "nostr-tools/pure"; console.log(getPublicKey(new Uint8Array(32).fill(27)))')
delivery_relay=
delivery_signer=
if [[ "${CAS_WALLET_TEST_AUTOMATIC:-no}" == yes || "${CAS_WALLET_TEST_DIRECT:-no}" == yes || -n "${CAS_WALLET_TEST_RELEASE_DIST:-}" ]]; then
    delivery_relay=wss://relay.example.com
    delivery_signer=$(node --input-type=module -e 'import {getPublicKey} from "nostr-tools/pure"; console.log(getPublicKey(new Uint8Array(32).fill(33)))')
fi
recipient=$(node --input-type=module -e 'import {getPublicKey} from "nostr-tools/pure"; console.log(getPublicKey(new Uint8Array(32).fill(28)))')
canonical=${CAS_WALLET_TEST_DIRECT_REAL:-no}
if [[ "${CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL:-no}" == yes ]]; then canonical=yes; fi
release_dist=${CAS_WALLET_TEST_RELEASE_DIST:-}
if [[ -n "$release_dist" ]]; then
    [[ "${CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL:-no}" == yes ]]
    dist=$(realpath "$release_dist")
else
    dist="$project/wallet/dist-fixture"
    WALLET_FIXTURE=yes WALLET_FIXTURE_CANONICAL="$canonical" WALLET_OWNER_PUBKEY="$owner" WALLET_RECEIVE_RELAY=wss://relay.example.com \
        WALLET_DELIVERY_RELAY="$delivery_relay" WALLET_DELIVERY_SIGNER_PUBKEY="$delivery_signer" \
        WALLET_MULTIPLE_ACCOUNTS="${CAS_WALLET_TEST_ACCOUNTS:-no}" \
        WALLET_DIRECT_CASHU="${CAS_WALLET_TEST_DIRECT:-no}" WALLET_AUTOMATIC_INBOX="${CAS_WALLET_TEST_AUTOMATIC_INBOX:-no}" \
        WALLET_CAS_RECEIVE="${CAS_WALLET_TEST_RECEIVE:-no}" npm run build
fi
env -i PATH="$PATH" CAS_TEST_PG_BIN="${CAS_TEST_PG_BIN:-/usr/lib/postgresql/18/bin}" \
    PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}" \
    PYTHONPATH="$project/tools/protocol-harness:$support:$reserve/tests:$reserve/collector" \
    CAS_NOSTR_BUNDLE="$goats/web/vendor/nostr.bundle.js" CAS_PLAYWRIGHT_MODULE="$CAS_PLAYWRIGHT_MODULE" \
    CAS_WALLET_TEST_DIST="$dist" CAS_WALLET_TEST_RELEASE_DIST="$release_dist" \
    CAS_WALLET_TEST_PREVIOUS_DIST="${CAS_WALLET_TEST_PREVIOUS_DIST:-}" \
    CAS_WALLET_TEST_UPGRADE_AT="${CAS_WALLET_TEST_UPGRADE_AT:-}" \
    CAS_WALLET_TEST_DELIVERY_SIGNER="$delivery_signer" \
    CAS_WALLET_TEST_SWAP_FAULT="${CAS_WALLET_TEST_SWAP_FAULT:-after}" \
    CAS_WALLET_TEST_RECEIVE="${CAS_WALLET_TEST_RECEIVE:-no}" \
    CAS_WALLET_TEST_DIRECT="${CAS_WALLET_TEST_DIRECT:-no}" \
    CAS_WALLET_TEST_DIRECT_REAL="${CAS_WALLET_TEST_DIRECT_REAL:-no}" CAS_WALLET_TEST_RECIPIENT="$recipient" \
    CAS_WALLET_TEST_AUTOMATIC_INBOX="${CAS_WALLET_TEST_AUTOMATIC_INBOX:-no}" \
    CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL="${CAS_WALLET_TEST_AUTOMATIC_INBOX_REAL:-no}" CAS_WALLET_TEST_OWNER="$owner" \
    CAS_WALLET_TEST_DELIVERY_FENCE="${CAS_WALLET_TEST_DELIVERY_FENCE:-no}" \
    CAS_WALLET_TEST_AUTOMATIC="${CAS_WALLET_TEST_AUTOMATIC:-no}" \
    CAS_WALLET_TEST_ACCOUNTS="${CAS_WALLET_TEST_ACCOUNTS:-no}" \
    CAS_WALLET_TEST_SCREENSHOTS="${CAS_WALLET_TEST_SCREENSHOTS:-}" \
    CAS_WALLET_TEST_MOBILE="${CAS_WALLET_TEST_MOBILE:-no}" \
    CAS_WALLET_TEST_CAMERA="${CAS_WALLET_TEST_CAMERA:-no}" \
    CAS_WALLET_TEST_EXPIRY="${CAS_WALLET_TEST_EXPIRY:-}" \
    CAS_WALLET_TEST_MELT_FAULT="${CAS_WALLET_TEST_MELT_FAULT:-}" CAS_WALLET_TEST_ISSUER_RUNTIME="$issuer_runtime" \
    "$nutshell/.venv/bin/python" -B "$here/driver.py" "$root" "$support" \
        "$binary" "$target/debug/examples/manual_wallet_fixture_inbox"
