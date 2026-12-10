#!/usr/bin/env bash
# Chromium wallet core integration for one isolated same-mint locked send.
set -euo pipefail
umask 077
: "${CAS_PLAYWRIGHT_MODULE:?Provide an installed Playwright module}"
: "${CAS_WALLET_TEST_ISSUER_ARCHIVE:?Provide the verified 7994 HOME issuer archive}"
goats=$(realpath "${1:?Pinned Lightning Goats checkout}")
nutshell=$(realpath "${2:?Pinned Nutshell checkout}")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
wallet=$(realpath "$here/..")
reserve="$goats/deploy/breez-reserve"
archive=$(realpath "$CAS_WALLET_TEST_ISSUER_ARCHIVE")
[[ "$(git -C "$goats" rev-parse HEAD)" == 4c49683ca6365410a7d060e4f54a809577d525c3 ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
printf 'b25de819fb70d886e414c4403bc06634474515fa9b6194e9c903fcdcd1a657f6  %s\n' "$archive" | sha256sum -c -
root=$(mktemp -d "${TMPDIR:-/tmp}/cas-locked-send.XXXXXX")
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/issuer"
tar --no-same-owner -xf "$archive" -C "$root/issuer"
cd "$wallet"
./node_modules/.bin/esbuild "$here/locked-send-entry.js" --bundle --outfile="$root/fixture.js"
env -i PATH="$PATH" \
    PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}" \
    PYTHONPATH="$wallet/../tools/protocol-harness:$nutshell:$reserve/tests:$reserve/collector" \
    CAS_PLAYWRIGHT_MODULE="$CAS_PLAYWRIGHT_MODULE" \
    "$nutshell/.venv/bin/python" -B "$here/locked-send.py" "$root" "$root/issuer" "$root/fixture.js" "$here/locked-send.cjs"
