#!/usr/bin/env bash
# Build the disconnected rehearsal only. The WSS domain is deliberately
# unresolvable and the archive contains no credentials or configuration.
set -euo pipefail
umask 077
export LC_ALL=C
cd "$(dirname -- "$0")/../.."
out=$(realpath -m -- "${1:?new output directory}")
mkdir -- "$out"
rev=$(git rev-parse --verify HEAD)
epoch=$(git show -s --format=%ct "$rev")
name="cas-internal-wallet-${rev:0:12}"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
git archive "$rev" -- LICENSE wallet web/vendor/{jsQR,qrcode}.{LICENSE,js} | tar -C "$tmp" -xf -
pkg="$tmp/$name"
mkdir -p "$pkg/wallet/agent" "$pkg/wallet/src"
cd "$tmp"
install -m 0644 LICENSE "$pkg/"
cd wallet
npm ci --offline --ignore-scripts --no-audit --no-fund
env -i PATH="$PATH" HOME="$HOME" LC_ALL=C \
    WALLET_RUNTIME_CONFIG=yes WALLET_CAS_RECEIVE=yes WALLET_MULTIPLE_ACCOUNTS=yes \
    WALLET_DIRECT_CASHU=yes WALLET_INTERNAL_ONLY=yes WALLET_DELIVERY_RELAY=wss://relay.example.com \
    WALLET_AGENT_BRIDGE=wss://wallet-agent.example.invalid/wallet-link node build.mjs
cp -R dist "$pkg/wallet/"
install -m 0644 agent/{mcp.mjs,bridge.mjs,serve.mjs,package.json,package-lock.json,README.md} "$pkg/wallet/agent/"
install -m 0644 src/agent-tools.js "$pkg/wallet/src/"
printf '{"type":"module"}\n' >"$pkg/wallet/src/package.json"
install -m 0644 package-lock.json "$pkg/wallet/"
cd "$pkg"
printf 'isolated-rehearsal-only\nrevision=%s\n' "$rev" > SOURCE
find . -type f -print0 | sort -z | xargs -0 sha256sum >"$tmp/manifest"
mv "$tmp/manifest" SHA256SUMS
sha256sum --check --strict --quiet SHA256SUMS
cd "$tmp"
tar --sort=name --format=gnu --numeric-owner --owner=0 --group=0 \
    --mtime="@$epoch" --mode=go-rwx,u=rwX -cf - "$name" | gzip -n -9 > "$out/$name.tar.gz"
cd "$out"
sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256"
