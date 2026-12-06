#!/usr/bin/env bash
set -euo pipefail

wallet=${1:?Pass a clean Cashu Wallet v1.0.2 checkout}
nutshell=${2:?Pass the pinned Nutshell checkout with its Poetry .venv}
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
fixtures="$here/../../tests/fixtures"
wallet_revision=46ae1d3b5565de29c23b3e030601566d12a37039
nutshell_revision=3ab0137b0c6b214cecc2f883be606a668ae74e60
[[ "$(git -C "$wallet" rev-parse HEAD)" == "$wallet_revision" ]]
[[ "$(git -C "$nutshell" rev-parse HEAD)" == "$nutshell_revision" ]]
core=android/app/src/main/java/com/cashu/me/Core
build=$(mktemp -d)
trap 'rm -rf -- "$build"' EXIT
# Extract the exact tracked source regardless of unrelated local files or changes.
git -C "$wallet" show "$wallet_revision:$core/PaymentRequestBuilder.kt" > "$build/PaymentRequestBuilder.kt"
git -C "$wallet" show "$wallet_revision:$core/Bech32.kt" > "$build/Bech32.kt"
kotlinc "$build/"*.kt "$here/"*.kt -include-runtime -d "$build/fixture.jar"
java -jar "$build/fixture.jar" > "$build/android-locked.txt"
java -jar "$build/fixture.jar" unlocked > "$build/android-unlocked.txt"
PYTHONPATH="$nutshell" "$nutshell/.venv/bin/python" - "$build/android-locked.txt" > "$build/nutshell-nut26.txt" <<'PY'
from pathlib import Path
import sys

from cashu.core.nuts import nut18, nut26

request = nut18.deserialize(Path(sys.argv[1]).read_text().strip())
print(nut26.serialize(request))
PY
install -m 0644 "$build/"*.txt "$fixtures/"
