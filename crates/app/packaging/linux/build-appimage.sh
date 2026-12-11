#!/usr/bin/env bash
set -euo pipefail

arch="$(uname -m)"
if [[ "$arch" != "x86_64" ]]; then
    echo "AppImages are only built for x86_64 (this machine is $arch)" >&2
    exit 1
fi

tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
apprun="$tools/AppRun-x86_64"
mkdir -p "$tools"
if [[ ! -s "$apprun" ]]; then
    curl --fail --location --silent --show-error \
        --output "$apprun.partial" \
        "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64"
    mv "$apprun.partial" "$apprun"
fi
chmod 0755 "$tools"/*

export NO_STRIP="${NO_STRIP:-1}"
cd "$(dirname "$0")/../../../.."
exec cargo packager --release --formats appimage "$@"
