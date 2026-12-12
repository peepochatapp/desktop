#!/usr/bin/env bash
# Sets the workspace version in Cargo.toml and the workspace entries of Cargo.lock.
# Usage: .github/scripts/set-version.sh <version>
set -euo pipefail

version="${1:?usage: set-version.sh <version>}"
semver='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'
if [[ ! $version =~ $semver ]]; then
    echo "Invalid version: $version" >&2
    exit 1
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
manifest="$root/Cargo.toml"

if ! awk -v version="$version" '
    /^\[/ { section = $0 }
    section == "[workspace.package]" && /^version = "/ && !done {
        print "version = \"" version "\""
        done = 1
        next
    }
    { print }
    END { if (!done) exit 1 }
' "$manifest" > "$manifest.tmp"; then
    rm -f "$manifest.tmp"
    echo "No version found in [workspace.package] of $manifest" >&2
    exit 1
fi
mv "$manifest.tmp" "$manifest"

cargo update --workspace --quiet --manifest-path "$manifest"
echo "Workspace version set to $version"
