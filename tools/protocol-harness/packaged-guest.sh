#!/usr/bin/env bash
# Clean source inputs only. Run unprivileged with loopback and no external route.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd)
test_driver=packaged_guest.py
goats_commit=43b57eb612cdad644feec2e4ab82ad3a3b98a4ad
extra=()
if [[ ${1:-} == --coupled ]]; then
    wallet=$(realpath -- "${CAS_TEST_WALLET_ROOT:?}")
    bundle=$(realpath -- "${CAS_MCP_BUNDLE:?}")
    [[ "$(git -C "$wallet" rev-parse HEAD)" == 7767b034e4f21ebb51c8b5bf8dc143aec0b3a2cd ]]
    [[ -z "$(git -C "$wallet" status --porcelain)" ]]
    [[ "$(sha256sum < "$bundle/SHA256SUMS")" == "a88fff1e8337538f9b94b2c4cec41593a807a2b374e84abffe4b2b556b0c62f8  -" ]]
    (cd "$bundle" && sha256sum --check --strict --quiet SHA256SUMS)
    extra=("CAS_TEST_WALLET_ROOT=$wallet" "CAS_MCP_BUNDLE=$bundle"
           "CAS_CHROMIUM=${CAS_CHROMIUM:?}" "CAS_MCP_PYTHON=${CAS_MCP_PYTHON:?}"
           "CAS_MCP_PYTHONPATH=${CAS_MCP_PYTHONPATH:-}")
fi
if [[ ${1:-} == --paired || ${1:-} == --coupled ]]; then
    shift
    test_driver=paired_guest.py
    goats_commit=f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c
fi
goats=$(realpath -- "${1:?Pinned Lightning Goats checkout}")
nutshell=$(realpath -- "${2:?Disposable Nutshell checkout with .venv}")
pg=$(realpath -- "${3:?PostgreSQL bin directory}")
binary=$(realpath -- "${4:?Verified isolated CAS executable}")
fallback=$(realpath -- "${5:?Verified compatible web fallback executable}")
[[ $(id -u) != 0 && $# == 5 && -x "$binary" && -x "$fallback" && -x "$nutshell/.venv/bin/python" ]]
[[ "$(git -C "$goats" rev-parse HEAD)" == "$goats_commit" ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
[[ -x "$pg/pg_verifybackup" && -x "$pg/pg_basebackup" ]]
python3 -IB -c 'import socket; assert [name for _, name in socket.if_nameindex()] == ["lo"]'
if [[ "$test_driver" == paired_guest.py ]]; then
    [[ "$(sha256sum < "$binary")" == "11b6710709b639e97cd98d1edb5b0e5e74966abccbc868f54d3aa8428d0018b1  -" ]]
    [[ "$(sha256sum < "$fallback")" == "aba8174dc41f89753935b535b34844f0a89abf7c6bd7133f52035ae7f576a7d5  -" ]]
fi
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
    CAS_TEST_GUEST_RECOVERY=1 CAS_TEST_PG_BIN="$pg" "${extra[@]}" \
    PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
    "$nutshell/.venv/bin/python" -B "$here/$test_driver" "$support" "$binary" "$fallback"
