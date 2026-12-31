#!/usr/bin/env bash
# Install a fresh disposable Nutshell fixture. Never use a service checkout.
set -euo pipefail
goats=$(realpath -- "${1:?Pass a pinned Lightning Goats checkout}")
nutshell=$(realpath -- "${2:?Pass a fresh disposable Nutshell checkout}")
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
patches="$goats/deploy/breez-reserve/mint"
[[ "$(git -C "$goats" rev-parse HEAD)" == 31fc04ef0462062fedd65c3d5b9c7cf8d01999f6 ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == 3ab0137b0c6b214cecc2f883be606a668ae74e60 ]]
[[ ! -e "$nutshell/.venv" && ! -L "$nutshell/.venv" ]]
git -C "$goats" diff --quiet HEAD -- deploy/breez-reserve/mint
cd "$nutshell"
git diff --quiet HEAD
git apply "$patches/nutshell.patch" "$patches/runtime-deps.patch"

# Nutshell imports the Spark adapter even when the harness selects GoatsReserve.
# Keep this dependency override local to installation. The harness independently
# verifies the two original patches on disk before it exercises the mint.
sha256sum --strict --check <<'EOF'
c9653f0f42e66a097d74d77d7309a705ea775d56d4e83b3fc66505931f4d5a5e  pyproject.toml
effedf14f87f2238172f3b2251ef515075c9ff927f9edcf3ca7cc437e044742c  poetry.lock
EOF
overlay="$here/spark-fixture.patch"
git apply "$overlay"
trap 'git apply --reverse "$overlay"' EXIT
export POETRY_VIRTUALENVS_IN_PROJECT=true POETRY_INSTALLER_RE_RESOLVE=false
poetry env use "$(command -v python)"
poetry install --only main --no-root --no-interaction
.venv/bin/python -I -c 'import importlib.metadata as m, breez_sdk_spark; assert m.version("breez-sdk-spark") == "0.32.0"'
