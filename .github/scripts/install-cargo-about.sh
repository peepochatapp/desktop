#!/usr/bin/env bash
# Installs the cargo-about version generate-licenses.py expects on x86_64 Linux runners.
set -euo pipefail

version=0.9.3
sha256=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4

name="cargo-about-$version-x86_64-unknown-linux-musl"
bin="${CARGO_HOME:-$HOME/.cargo}/bin"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl --fail --silent --show-error --location --retry 5 --retry-all-errors \
    --output "$work/$name.tar.gz" \
    "https://github.com/EmbarkStudios/cargo-about/releases/download/$version/$name.tar.gz"
echo "$sha256  $work/$name.tar.gz" | sha256sum --check --quiet
tar --extract --gzip --file "$work/$name.tar.gz" --directory "$work"
mkdir -p "$bin"
install -m 755 "$work/$name/cargo-about" "$bin/cargo-about"
"$bin/cargo-about" --version
