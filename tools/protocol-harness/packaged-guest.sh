#!/usr/bin/env bash
# Clean source inputs only. Run unprivileged with loopback and no external route.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd)
test_driver=packaged_guest.py
goats_commit=43b57eb612cdad644feec2e4ab82ad3a3b98a4ad
extra=()
receipts=1
both=no
binding=no
interrupted=no
network_relay=no
if [[ ${1:-} == --nak ]]; then
    [[ $# == 7 ]]
    case "$2" in
        --inbox|--inbox-both|--delivery|--binding-return|--binding-return-both) ;;
        *) exit 2 ;;
    esac
    : "${CAS_TEST_WALLET_PAIR:?Use the verified offline browser pair}"
    [[ ${CAS_TEST_NAK:?Path to reviewed nak} == /* && -x $CAS_TEST_NAK && ! -L $CAS_TEST_NAK ]]
    [[ ${CAS_TEST_NAK_SHA256:?Independent pin for nak} =~ ^[a-f0-9]{64}$ ]]
    network_relay=yes
    shift
fi
if [[ ${1:-} == --binding-return || ${1:-} == --binding-return-both ]]; then
    : "${CAS_TEST_WALLET_PAIR:?Use the verified offline browser pair}"
    interrupted=yes
    mode=${1/-return/}
    shift
    set -- "$mode" "$@"
fi
if [[ ${1:-} == --guest-automatic || ${1:-} == --guest-transition ]]; then
    [[ $# == 6 ]]
    test_driver=guest_automatic.py
    extra=("CAS_TEST_GUEST_MODE=$1")
    shift
fi
if [[ ${1:-} == --binding || ${1:-} == --binding-both || ${1:-} == --inbox-both ]]; then
    if [[ $1 != --inbox-both ]]; then binding=yes; fi
    if [[ $1 != --binding ]]; then both=yes; fi
    shift
    set -- --inbox "$@"
fi
if [[ ${1:-} == --inbox-pages || ${1:-} == --delivery ]]; then
    if [[ $1 == --delivery ]]; then
        receipts=8
        : "${CAS_TEST_WALLET_PAIR:?Use the verified offline browser pair}"
    else
        receipts=54
    fi
    shift
    set -- --inbox "$@"
fi
if [[ ${1:-} == --coupled || ${1:-} == --inbox ]]; then
    wallet=$(realpath -- "${CAS_TEST_WALLET_ROOT:?}")
    test_revision=7767b034e4f21ebb51c8b5bf8dc143aec0b3a2cd
    if [[ $1 == --inbox ]]; then
        test_revision=c879c868e716e261d8cd8d5858b2626131b05164
        if [[ $binding == no && $both == no && $receipts == 1 &&
              $(git -C "$wallet" rev-parse HEAD) == 81ed158ead7d4281bff307b61f961eae4dd7f2c9 ]]; then
            test_revision=81ed158ead7d4281bff307b61f961eae4dd7f2c9
        fi
    fi
    [[ "$(git -C "$wallet" rev-parse HEAD)" == "$test_revision" ]]
    [[ -z "$(git -C "$wallet" status --porcelain)" ]]
    bundle=$(realpath -- "${CAS_MCP_BUNDLE:?}")
    [[ "$(sha256sum < "$bundle/SHA256SUMS")" == "a88fff1e8337538f9b94b2c4cec41593a807a2b374e84abffe4b2b556b0c62f8  -" ]]
    (cd "$bundle" && sha256sum --check --strict --quiet SHA256SUMS)
    extra=("CAS_TEST_WALLET_ROOT=$wallet" "CAS_MCP_BUNDLE=$bundle"
           "CAS_CHROMIUM=${CAS_CHROMIUM:?}" "CAS_MCP_PYTHON=${CAS_MCP_PYTHON:?}"
           "CAS_MCP_PYTHONPATH=${CAS_MCP_PYTHONPATH:-}")
fi
if [[ ${1:-} == --paired || ${1:-} == --coupled || ${1:-} == --inbox ]]; then
    test_driver=paired_guest.py
    if [[ $1 == --inbox ]]; then
        test_driver=pilot_inbox.py
    fi
    shift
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
if [[ $test_driver == guest_automatic.py || $both == yes ]]; then
    [[ ${CAS_TEST_GUEST_SHA256:?Expected checksum of the isolated opt-in binary} =~ ^[a-f0-9]{64}$ ]]
    [[ "$(sha256sum < "$binary")" == "$CAS_TEST_GUEST_SHA256  -" ]]
    if [[ ${extra[0]} == CAS_TEST_GUEST_MODE=--guest-transition || $both == yes ]]; then
        [[ "$(sha256sum < "$fallback")" == "11b6710709b639e97cd98d1edb5b0e5e74966abccbc868f54d3aa8428d0018b1  -" ]]
    else
        [[ "$(sha256sum < "$fallback")" == "aba8174dc41f89753935b535b34844f0a89abf7c6bd7133f52035ae7f576a7d5  -" ]]
    fi
elif [[ "$test_driver" != packaged_guest.py ]]; then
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
if [[ $test_driver == pilot_inbox.py ]]; then
    work=$(mktemp -d /tmp/cas-browser.XXXXXXXX)
else
    work=$(mktemp -d)
fi
trap 'rm -rf -- "$work"' EXIT
if [[ $test_driver == pilot_inbox.py ]]; then
    git -C "$wallet" archive HEAD -- wallet web/vendor/{jsQR,qrcode}.{LICENSE,js} | tar -xf - -C "$work"
    # Symlinks to another checkout put that checkout's path in esbuild
    # source comments. Use the archived lockfiles in a clean local tree.
    for package in wallet wallet/agent; do
        npm --prefix "$work/$package" ci --offline --ignore-scripts --no-fund --no-audit
    done
    install -m 0644 "$here"/pilot-{inbox,assets}.mjs "$work/wallet/agent/"
    install -m 0644 "$here"/historical-wallets.mjs "$work/wallet/agent/"
    install -m 0644 "$here"/full-value.mjs "$work/wallet/agent/"
    install -m 0644 "$here"/pending-return.mjs "$work/wallet/agent/"
    install -m 0644 "$here"/{relay-edge,observe-relay}.mjs "$work/wallet/agent/"
    if [[ -n ${CAS_TEST_WALLET_PAIR:-} ]]; then
        [[ $test_revision == c879c868e716e261d8cd8d5858b2626131b05164 ]]
        python3 -IB "$here/wallet_pair.py" extract "$CAS_TEST_WALLET_PAIR" "$work/wallet-pair"
        extra+=("CAS_TEST_PACKAGED_ASSETS=yes")
    fi
    if [[ $binding == yes ]]; then
        test_driver=historical_wallets.py
    fi
    names=IP:127.0.0.1,DNS:wallet-agent.example.invalid,DNS:wallet.lightning-goats.com
    if [[ $network_relay == yes ]]; then
        names+=,DNS:relay.example.com
        extra+=("CAS_TEST_NAK=$CAS_TEST_NAK" "CAS_TEST_NAK_SHA256=$CAS_TEST_NAK_SHA256")
    fi
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 \
        -subj /CN=localhost -addext "subjectAltName=$names" \
        -keyout "$work/server.key" -out "$work/server.crt" 2>"$work/openssl.log"
    extra[0]="CAS_TEST_WALLET_ROOT=$work"
    extra+=("NODE_EXTRA_CA_CERTS=$work/server.crt" "CAS_TEST_INBOX_RECEIPTS=$receipts"
            "CAS_TEST_WALLET_REVISION=$test_revision" "CAS_TEST_INBOX_BOTH=$both"
            "CAS_TEST_INTERRUPT_RETURN=$interrupted")
fi
support="$work/mint"
mkdir "$support"
git -C "$goats" archive HEAD -- deploy/breez-reserve/{mint,tests,collector} web/vendor/nostr.bundle.js | tar -xf - -C "$work"
git -C "$nutshell" archive HEAD | tar -xf - -C "$support"
reserve="$work/deploy/breez-reserve"
(
    cd "$support"
    # A temporary path below a worktree can make git apply silently
    # skip every upstream path. Pin each patched file, including the
    # one that differs between the two allowed Goats revisions.
    GIT_CEILING_DIRECTORIES="$(dirname "$PWD")" git apply \
        "$reserve/mint/nutshell.patch" "$reserve/mint/runtime-deps.patch"
    case "$goats_commit" in
        43b57eb612cdad644feec2e4ab82ad3a3b98a4ad) write=d63c6897b9457b29c17fd1da915e99b97c38c6d8a8fa8ca2f46b5a4f752880d8 ;;
        f8b4ad9b4ddef5f993b6185ccce78bd20a145a7c) write=a72db7ecfe72dac472fc090ff9f534c1e0acba1ae4d42a80e1462bf926651a09 ;;
        *) exit 2 ;;
    esac
    sha256sum --check --strict --quiet <<EOF
$write  cashu/mint/db/write.py
ab91cc9cb4af2d990b6f6cd5e5bfe5f3e32d6ab731ecf7d5d03cb4c7e757c091  cashu/mint/ledger.py
35562475467f2141af8632fd44d964956d3aa4f2cffa91d5405208a7659be96f  cashu/mint/watchdog.py
862e8e44110788ffb3969f9f9a57292a1ce0226bc54b8e47cabce5e2dac5fac9  cashu/lightning/__init__.py
c9653f0f42e66a097d74d77d7309a705ea775d56d4e83b3fc66505931f4d5a5e  pyproject.toml
effedf14f87f2238172f3b2251ef515075c9ff927f9edcf3ca7cc437e044742c  poetry.lock
EOF
)
install -m 0644 "$reserve/mint/adapter.py" "$support/cashu/lightning/goats_reserve.py"
install -m 0644 "$reserve/mint/"{goats_watchdog,goats_fee_conversion}.py "$support/cashu/lightning/"
install -m 0644 "$reserve/mint/lg_mint.py" "$reserve/collector/operator_proofs.py" "$support/"
cd "$work"
env -i PATH="$pg:$PATH" LC_ALL=C HOME="$work" PYTHONNOUSERSITE=1 \
    CAS_TEST_GUEST_RECOVERY=1 CAS_TEST_PG_BIN="$pg" "${extra[@]}" \
    PYTHONPATH="$support:$reserve/tests:$reserve/collector" \
    "$nutshell/.venv/bin/python" -B "$here/$test_driver" "$support" "$binary" "$fallback"
