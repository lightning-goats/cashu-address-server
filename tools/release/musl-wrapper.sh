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
ddda36702c67db44c389433d51df6f2e9b802c4ce548fbb2b6070fb77ac4bd5d  musl-dev_1.2.6-1_amd64.deb
31a3989eaab498ea59d864ab6aa7475bcdf325c0dcb01c380c5ce9247d52c69c  musl-tools_1.2.6-1_amd64.deb
0c2ed04d7989a4b6043fd1cf0b0fce05cf1e5aa4b7bcd63f1b28fb72c0fd60de  musl_1.2.6-1_amd64.deb
CHECKSUMS
    for package in musl{,-dev,-tools}_1.2.6-1_amd64.deb; do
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
