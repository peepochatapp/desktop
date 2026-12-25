#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
manifest="$repo_root/.github/libmpv/manifest.json"

platform=""
out_dir="$repo_root/crates/app/packaging/libmpv"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --platform) platform="$2"; shift 2 ;;
        --out-dir) out_dir="$2"; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done

if [[ -z "$platform" ]]; then
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform="linux-x86_64" ;;
        Darwin-arm64) platform="macos-arm64" ;;
        MINGW*|MSYS*|CYGWIN*) platform="windows-x64" ;;
        *) echo "Unsupported platform: $(uname -s)-$(uname -m)" >&2; exit 1 ;;
    esac
fi

py="$(command -v python3 || command -v python)"
read -r release_repo release_tag < <(
    "$py" - "$manifest" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
print(data["release_repo"], data["release_tag"])
PY
)
release_repo="${LIBMPV_REPO:-${release_repo%$'\r'}}"
release_tag="${LIBMPV_TAG:-${release_tag%$'\r'}}"

case "$platform" in
    linux-x86_64)
        archive_name="libmpv-$platform.tar.gz"
        lib_name="libmpv.so.2"
        ;;
    macos-arm64)
        archive_name="libmpv-$platform.tar.gz"
        lib_name="libmpv.2.dylib"
        ;;
    windows-x64)
        archive_name="libmpv-$platform.zip"
        lib_name="libmpv-2.dll"
        ;;
    *)
        echo "Unsupported platform: $platform" >&2
        exit 1
        ;;
esac

base_url="https://github.com/$release_repo/releases/download/$release_tag"
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT

auth_args=()
if [[ -n "${GH_TOKEN:-}" ]]; then
    auth_args=(-H "Authorization: Bearer $GH_TOKEN")
fi

echo "==> Fetching $archive_name from $release_repo@$release_tag"
if ! curl --fail --location --retry 3 --retry-delay 2 --silent --show-error ${auth_args[@]+"${auth_args[@]}"} \
    --output "$tmp_dir/SHA256SUMS.txt" "$base_url/SHA256SUMS.txt"; then
    echo "::error::Could not download $base_url/SHA256SUMS.txt. Run the Build libmpv workflow in $release_repo for tag $release_tag first." >&2
    exit 1
fi

expected_sha="$(awk -v name="$archive_name" '{ sub(/\r$/, "") } $2 == name || $2 == "*" name { print $1; exit }' "$tmp_dir/SHA256SUMS.txt")"
if [[ -z "$expected_sha" ]]; then
    echo "::error::SHA256SUMS.txt does not contain an entry for $archive_name" >&2
    exit 1
fi

curl --fail --location --retry 3 --retry-delay 2 --silent --show-error ${auth_args[@]+"${auth_args[@]}"} \
    --output "$tmp_dir/$archive_name" "$base_url/$archive_name"

"$py" - "$tmp_dir/$archive_name" "$expected_sha" <<'PY'
import hashlib, sys
h = hashlib.sha256()
with open(sys.argv[1], "rb") as f:
    for chunk in iter(lambda: f.read(1 << 16), b""):
        h.update(chunk)
got = h.hexdigest()
if got != sys.argv[2]:
    sys.exit(f"SHA-256 mismatch for {sys.argv[1]}: expected {sys.argv[2]}, got {got}")
PY

mkdir -p "$tmp_dir/extract" "$out_dir"
if [[ "$archive_name" == *.zip ]]; then
    "$py" - "$tmp_dir/$archive_name" "$tmp_dir/extract" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as zf:
    zf.extractall(sys.argv[2])
PY
else
    tar -xzf "$tmp_dir/$archive_name" -C "$tmp_dir/extract"
fi

if [[ ! -f "$tmp_dir/extract/$lib_name" ]]; then
    echo "::error::Archive $archive_name did not contain $lib_name" >&2
    exit 1
fi

cp "$tmp_dir/extract/$lib_name" "$out_dir/$lib_name"
ls -lh "$out_dir/$lib_name"
echo "==> Installed verified $out_dir/$lib_name"
