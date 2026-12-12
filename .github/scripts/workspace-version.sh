#!/usr/bin/env bash
# Prints the version in the [workspace.package] section of Cargo.toml.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
awk '
    /^\[/ { section = $0 }
    section == "[workspace.package]" && /^version = "/ {
        split($0, parts, "\"")
        print parts[2]
        found = 1
        exit
    }
    END { if (!found) exit 1 }
' "$root/Cargo.toml"
