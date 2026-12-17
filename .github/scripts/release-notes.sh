#!/usr/bin/env bash
# Writes Markdown release notes for the commits in <previous tag>..<ref> to stdout.
#
# Notes come from Conventional Commit subjects: feat is listed as New, fix as Fixed and perf as
# Performance. Every other type is left out, as are commits that only touch files that don't ship
# (the same paths plan-release.sh ignores). With no previous tag, the whole history up to <ref> is
# used. With TAG and GH_REPO set, a link to the full comparison is appended.
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo "Usage: $0 <ref> [previous tag]" >&2
    exit 2
fi

ref="$(git rev-parse --verify "$1^{commit}")"
previous="${2:-}"
range="$ref"
if [[ -n $previous ]]; then
    range="$(git rev-parse --verify "$previous^{commit}")..$ref"
fi

subject_re='^(feat|fix|perf)(\([^)]*\))?!?:[[:space:]]+(.+)$'
new=()
fixed=()
performance=()

while IFS= read -r subject; do
    [[ $subject =~ $subject_re ]] || continue
    entry="${BASH_REMATCH[3]}"
    entry="${entry%"${entry##*[![:space:]]}"}"
    [[ -z $entry ]] && continue
    case "${BASH_REMATCH[1]}" in
        feat) new+=("$entry") ;;
        fix) fixed+=("$entry") ;;
        perf) performance+=("$entry") ;;
    esac
done < <(git log --reverse --no-merges --format=%s "$range" -- . \
    ':(exclude).github/' ':(exclude)*.md' ':(exclude)LICENSE' \
    ':(exclude).gitignore' ':(exclude).env.example')

section() {
    local heading="$1"
    shift
    [[ $# -eq 0 ]] && return
    printf '## %s\n\n' "$heading"
    printf -- '- %s\n' "$@"
    printf '\n'
}

if [[ ${#new[@]} -eq 0 && ${#fixed[@]} -eq 0 && ${#performance[@]} -eq 0 ]]; then
    printf 'No user-facing changes.\n\n'
else
    section New "${new[@]}"
    section Fixed "${fixed[@]}"
    section Performance "${performance[@]}"
fi

if [[ -n $previous && -n ${TAG:-} && -n ${GH_REPO:-} ]]; then
    printf '**Full changelog**: https://github.com/%s/compare/%s...%s\n' "$GH_REPO" "$previous" "$TAG"
fi
