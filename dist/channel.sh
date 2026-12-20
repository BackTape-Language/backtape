#!/bin/sh
# Decides what a release channel publishes now, from the branches and the v* tags. Prints
# go=, and when true sha= and version=, for .github/workflows/channels.yml.
#
#   CHANNEL=stable|beta|nightly dist/channel.sh
#
# PATCH=true      stable only: a fix release (Z), not the monthly one (Y)
# PUSHED=SHA      release this commit, not the head of the channel's branch
# DRY_RUN=true    plan even if there is nothing new to release
# BETA_AGE_DAYS   days since the last beta; a beta younger than 27 days waits
#
# A beta also needs a NEWLOG.md in the commit it is built from: what is new in it, the risks found in
# testing, and why. release.yml puts it in the release notes and attaches it.
set -eu
channel=${CHANNEL:?}

skip() {
    echo "nothing to release: $1" >&2
    echo "go=false"
    exit 0
}

sha=${PUSHED:-$(git rev-parse -q --verify "origin/$channel" || true)}
if [ -z "$sha" ] && [ "${DRY_RUN:-}" = true ]; then sha=$(git rev-parse HEAD); fi
[ -n "$sha" ] || skip "there is no $channel branch"

case $channel in
    stable) released='^v[0-9]+\.[0-9]+\.[0-9]+$' ;;
    beta | nightly) released="-$channel\." ;;
    *) echo "unknown channel $channel" >&2 && exit 2 ;;
esac
if [ "${DRY_RUN:-}" != true ]; then
    ! git tag --points-at "$sha" | grep -qE -- "$released" || skip "$sha is already a $channel release"
    if [ "$channel" = beta ] && [ -n "${BETA_AGE_DAYS:-}" ] && [ "$BETA_AGE_DAYS" -lt 27 ]; then
        skip "the last beta is $BETA_AGE_DAYS days old"
    fi
    if [ "$channel" = beta ]; then
        git cat-file -e "$sha:NEWLOG.md" 2>/dev/null || skip "the beta has no NEWLOG.md"
    fi
fi

# X stays at 2. The newest stable 2.Y.Z decides what comes next.
last=$(git tag -l 'v2.*' | sed -n 's/^v\(2\.[0-9]*\.[0-9]*\)$/\1/p' | sort -t. -k2,2n -k3,3n | tail -1)
if [ -z "$last" ]; then
    minor=2.0.0
else
    y=${last#2.}
    minor=2.$((${y%.*} + 1)).0
fi

case $channel in
    stable)
        if [ "${PATCH:-}" = true ]; then
            [ -n "$last" ] || { echo "there is no 2.x release to patch" >&2; exit 1; }
            version=${last%.*}.$((${last##*.} + 1))
        else
            version=$minor
        fi
        ;;
    beta)
        n=$(git tag -l "v$minor-beta.*" | sed 's/.*-beta\.//' | sort -n | tail -1)
        version=$minor-beta.$((${n:-0} + 1))
        ;;
    nightly) version=$minor-nightly.$(date -u +%Y%m%d).${GITHUB_RUN_NUMBER:-0} ;;
esac
printf 'go=true\nsha=%s\nversion=%s\n' "$sha" "$version"
