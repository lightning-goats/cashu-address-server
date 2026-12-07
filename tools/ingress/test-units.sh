#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

# Static verification with an existing executable. This does not start units,
# create service accounts, or exercise the host's sandbox and egress policy.
for unit in "$here/../../deploy/native/systemd/"*.service; do
    sed -E 's@^ExecStart=.*@ExecStart=/usr/bin/true@' "$unit" > "$root/$(basename "$unit")"
done
cp "$here/../../deploy/native/systemd/cas.slice" "$here/../../deploy/native/systemd/"*.timer "$root/"
systemd-analyze verify --man=no "$root/"*.service "$root/"*.timer "$root/cas.slice"
