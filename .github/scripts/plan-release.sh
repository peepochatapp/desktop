#!/usr/bin/env bash
# Decides what the Release workflow builds and writes the plan to $GITHUB_OUTPUT.
#
# nightly: builds HEAD of the default branch as <target>-nightly.<yyyymmdd>.<run number>. Scheduled
#   runs skip when nothing that ships landed since the last published nightly: changes to .github,
#   Markdown, LICENSE, .gitignore and .env.example and the stable version commits don't count, and
#   manual runs always build. <target> is the workspace version, or the patch after the latest
#   stable release once that version has shipped.
# stable: rebuilds the commit of the latest published nightly, so stable only ships a build nightly
#   users already ran, as the version that nightly previewed unless VERSION_INPUT overrides it.
set -euo pipefail

: "${EVENT_NAME:?}" "${GITHUB_REF:?}" "${DEFAULT_BRANCH:?}" "${RUN_NUMBER:?}" "${GITHUB_OUTPUT:?}"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
stable_re='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
nightly_re='^v([0-9]+\.[0-9]+\.[0-9]+)-nightly\.[0-9]{8}\.[0-9]+$'

fail() {
    echo "::error::$1" >&2
    exit 1
}

output() {
    echo "$1=$2" >> "$GITHUB_OUTPUT"
    echo "$1=$2"
}

version_gt() {
    [[ $1 != "$2" && $(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1) == "$1" ]]
}

tag_exists() {
    git rev-parse --quiet --verify "refs/tags/$1" > /dev/null || grep --quiet --line-regexp --fixed-strings "$1" <<< "$releases"
}

channel="${CHANNEL:-nightly}"
if [[ $EVENT_NAME == schedule ]]; then
    channel=nightly
fi
if [[ $channel != nightly && $channel != stable ]]; then
    fail "Unknown release channel: $channel"
fi
if [[ $GITHUB_REF != "refs/heads/$DEFAULT_BRANCH" ]]; then
    fail "Releases are cut from $DEFAULT_BRANCH only, not $GITHUB_REF."
fi

releases="$(gh release list --exclude-drafts --limit 1000 --json tagName,publishedAt \
    --jq 'sort_by(.publishedAt) | reverse | .[].tagName')"
latest_nightly="$(grep -E "$nightly_re" <<< "$releases" | head -n 1 || true)"
latest_stable="$(grep -E "$stable_re" <<< "$releases" | sort -V | tail -n 1 || true)"
head_sha="$(git rev-parse HEAD)"

if [[ $channel == nightly ]]; then
    if [[ $EVENT_NAME == schedule && -n $latest_nightly ]]; then
        nightly_sha="$(git rev-parse "$latest_nightly^{commit}")"
        release_commit_re='^chore\(release\): v[0-9]+\.[0-9]+\.[0-9]+$'
        bot_email='41898282+github-actions[bot]@users.noreply.github.com'
        changed=false
        if ! git merge-base --is-ancestor "$nightly_sha" "$head_sha"; then
            echo "$latest_nightly was built from $nightly_sha, which is not on $DEFAULT_BRANCH."
            changed=true
        fi
        while IFS=$'\t' read -r sha email subject; do
            [[ -z $sha ]] && continue
            if [[ $email == "$bot_email" && $subject =~ $release_commit_re ]]; then
                continue
            fi
            echo "Shipped files changed in $sha: $subject"
            changed=true
        done < <(git log --format=$'%H\t%ae\t%s' "$nightly_sha..$head_sha" -- . \
            ':(exclude).github/' ':(exclude)*.md' ':(exclude)LICENSE' \
            ':(exclude).gitignore' ':(exclude).env.example')
        if [[ $changed != true ]]; then
            echo "Nothing that ships has changed since $latest_nightly."
            output release false
            exit 0
        fi
    fi

    target="$("$script_dir/workspace-version.sh")"
    if [[ ! "v$target" =~ $stable_re ]]; then
        fail "The workspace version $target must be a plain X.Y.Z version."
    fi
    if [[ -n $latest_stable ]] && ! version_gt "$target" "${latest_stable#v}"; then
        IFS=. read -r major minor patch <<< "${latest_stable#v}"
        target="$major.$minor.$((patch + 1))"
    fi

    version="$target-nightly.$(date -u +%Y%m%d).$RUN_NUMBER"
    ref="$head_sha"
    title="Peepochat Nightly $version"
    prerelease=true
    previous_tag="$latest_nightly"
else
    if [[ $EVENT_NAME != workflow_dispatch ]]; then
        fail "Stable releases are only created manually."
    fi
    if [[ -z $latest_nightly ]]; then
        fail "There is no published nightly. Stable releases rebuild the latest nightly's commit."
    fi
    ref="$(git rev-parse "$latest_nightly^{commit}")"
    if ! git merge-base --is-ancestor "$ref" "$head_sha"; then
        fail "$latest_nightly was built from $ref, which is not on $DEFAULT_BRANCH."
    fi

    version="${VERSION_INPUT:-}"
    version="${version#v}"
    if [[ -z $version ]]; then
        [[ $latest_nightly =~ $nightly_re ]]
        version="${BASH_REMATCH[1]}"
    fi
    if [[ ! "v$version" =~ $stable_re ]]; then
        fail "Stable versions must be plain X.Y.Z versions, not $version."
    fi
    if [[ -n $latest_stable ]] && ! version_gt "$version" "${latest_stable#v}"; then
        fail "v$version must be newer than the latest stable release, $latest_stable."
    fi
    echo "Promoting $latest_nightly ($ref) to v$version."

    title="Peepochat v$version"
    prerelease=false
    previous_tag="$latest_stable"
fi

tag="v$version"
if tag_exists "$tag"; then
    fail "$tag already exists."
fi

output release true
output channel "$channel"
output ref "$ref"
output version "$version"
output tag "$tag"
output title "$title"
output prerelease "$prerelease"
output previous_tag "$previous_tag"
