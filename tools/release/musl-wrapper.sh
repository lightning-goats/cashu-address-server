#!/usr/bin/env bash
# Relocate the exact Ubuntu musl compiler packages into a private build prefix.
set -euo pipefail
packages=$(realpath "${1:?Pass the directory containing the three pinned .deb files}")
destination=$(realpath -m "${2:?Pass a new destination directory}")
mkdir -- "$destination"
root="$destination/sysroot"
mkdir "$root"
(
    cd "$packages"
    sha256sum --check <<'CHECKSUMS'
6a254be70caa3515b04e5b1abd048bc158ad6cd58a5c61a907d3deb744104dc1  musl-dev_1.2.5-3build1_amd64.deb
db41428e8dc59fe0f9f299e5a2f33efa842fe7abf50359e3aedac236b11de49e  musl-tools_1.2.5-3build1_amd64.deb
ab4117a96375bd25db6be0be00fc1552d1747b7ed2401e96c48171a9e309c5b3  musl_1.2.5-3build1_amd64.deb
CHECKSUMS
    for package in musl_1.2.5-3build1_amd64.deb musl-dev_1.2.5-3build1_amd64.deb musl-tools_1.2.5-3build1_amd64.deb; do
        dpkg-deb -x "$package" "$root"
    done
)
python3 - "$root" "$destination" <<'PY'
from pathlib import Path
import sys

root, destination = map(Path, sys.argv[1:])
spec = (root / "usr/lib/x86_64-linux-musl/musl-gcc.specs").read_text()
for path in ("/usr/include/x86_64-linux-musl", "/usr/lib/x86_64-linux-musl"):
    spec = spec.replace(path, str(root) + path)
(destination / "musl-gcc.specs").write_text(spec)
PY
cat > "$destination/musl-gcc" <<'WRAPPER'
#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
exec x86_64-linux-gnu-gcc "$@" -specs "$here/musl-gcc.specs"
WRAPPER
chmod 0755 "$destination/musl-gcc"
