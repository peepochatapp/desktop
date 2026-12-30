#!/usr/bin/env bash
# Ad-hoc signs the packaged app before cargo-packager puts it in the disk image.
# The disk image stays unsigned because Gatekeeper blocks ad-hoc signed ones.
set -euo pipefail

if [[ ${CARGO_PACKAGER_FORMAT:-} != dmg ]]; then
    exit 0
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
app="${PACKAGER_OUT_DIR:-${CARGO_TARGET_DIR:-$root/target}/release}/Peepochat.app"
if [[ ! -d $app ]]; then
    echo "Expected $app to be packaged before the disk image. Use --formats app,dmg." >&2
    exit 1
fi

xattr -cr "$app"
codesign --force --sign - "$app/Contents/Frameworks/libmpv.2.dylib"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
