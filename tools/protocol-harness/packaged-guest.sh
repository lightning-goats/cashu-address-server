#!/usr/bin/env bash
# Clean source inputs only. Run unprivileged with loopback and no external route.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd)
goats=$(realpath -- "${1:?Pinned Lightning Goats checkout}")
nutshell=$(realpath -- "${2:?Disposable Nutshell checkout with .venv}")
pg=$(realpath -- "${3:?PostgreSQL bin directory}")
binary=$(realpath -- "${4:?Verified isolated CAS executable}")
fallback=$(realpath -- "${5:?Verified compatible web fallback executable}")
[[ $(id -u) != 0 && $# == 5 && -x "$binary" && -x "$fallback" && -x "$nutshell/.venv/bin/python" ]]
[[ "$(git -C "$goats" rev-parse HEAD)" == 43b57eb612cdad644feec2e4ab82ad3a3b98a4ad ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
[[ -x "$pg/pg_verifybackup" && -x "$pg/pg_basebackup" ]]
python3 -IB -c 'import socket; assert [name for _, name in socket.if_nameindex()] == ["lo"]'
# A trusted digest/signature from the independent handoff must be checked
# before extraction. The file inventory is an additional consistency check.
for exe in "$binary" "$fallback"; do
    [[ "${exe##*/}" == cashu-address-server ]]
    (cd "$(dirname "$exe")" && sha256sum --check --strict --quiet SHA256SUMS)
    "$exe" version
done
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
support="$work/mint"
mkdir "$support"
git -C "$goats" archive HEAD -- deploy/breez-reserve/{mint,tests,collector} web/vendor/nostr.bundle.js | tar -xf - -C "$work"
git -C "$nutshell" archive HEAD | tar -xf - -C "$support"
reserve="$work/deploy/breez-reserve"
(
    cd "$support"
    git apply "$reserve/mint/nutshell.patch" "$reserve/mint/runtime-deps.patch"
)
install -m 0644 "$reserve/mint/adapter.py" "$support/cashu/lightning/goats_reserve.py"
install -m 0644 "$reserve/mint/"{goats_watchdog,goats_fee_conversion}.py "$support/cashu/lightning/"
install -m 0644 "$reserve/mint/lg_mint.py" "$reserve/collector/operator_proofs.py" "$support/"
cd "$work"
env -i PATH="$pg:$PATH" LC_ALL=C HOME="$work" PYTHONNOUSERSITE=1 \
    CAS_TEST_GUEST_RECOVERY=1 CAS_TEST_PG_BIN="$pg" \
    PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
    "$nutshell/.venv/bin/python" -B "$here/packaged_guest.py" "$support" "$binary" "$fallback"
