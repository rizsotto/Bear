#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Finds the newest Fedora release and appends it to versions.env, pinned by
# digest, when it is not listed yet. With --rawhide, also pins today's
# rawhide (replacing an older rawhide pin). Needs podman and skopeo.
#
# Usage: tests/consumer/pull-versions.sh [--rawhide]
#
# Exit 0 = done (changed or not), 3 = harness error. POSIX sh.

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
VERSIONS="$HERE/versions.env"
REGISTRY=registry.fedoraproject.org/fedora

fail() {
    printf '[consumer] ERROR: %s\n' "$*" >&2
    exit 3
}

RAWHIDE=0
case "${1:-}" in
    '') ;;
    --rawhide) RAWHIDE=1 ;;
    *) fail "unknown argument: $1" ;;
esac

command -v podman >/dev/null 2>&1 || fail "podman not found"
command -v skopeo >/dev/null 2>&1 || fail "skopeo not found"

# Multi-arch index digest of a tag.
digest_of() {
    skopeo inspect --format '{{.Digest}}' "docker://$REGISTRY:$1"
}

# 0 when the tag is a released Fedora (not a prerelease); read in a container.
is_release() {
    podman run --rm "$REGISTRY:$1" sh -c '. /etc/os-release; case "$VERSION" in *Prerelease*) exit 1 ;; esac' \
        >/dev/null 2>&1
}

# Start from the newest listed release and step up while a newer one exists.
_n="$(sed -n 's/^f\([0-9]*\)=.*/\1/p' "$VERSIONS" | sort -n | tail -n 1)"
[ -n "$_n" ] || fail "versions.env lists no fNN entry"
while skopeo inspect --format '{{.Digest}}' "docker://$REGISTRY:$((_n + 1))" >/dev/null 2>&1 \
        && is_release "$((_n + 1))"; do
    _n=$((_n + 1))
done

if grep -q "^f$_n=" "$VERSIONS"; then
    printf '[consumer] newest release f%s is listed\n' "$_n" >&2
else
    _d="$(digest_of "$_n")" || fail "no digest for fedora:$_n"
    printf 'f%s=%s@%s\n' "$_n" "$REGISTRY" "$_d" >>"$VERSIONS"
    printf '[consumer] added f%s\n' "$_n" >&2
fi

if [ "$RAWHIDE" -eq 1 ]; then
    _d="$(digest_of rawhide)" || fail "no digest for fedora:rawhide"
    _tmp="$(mktemp)"
    grep -v '^rawhide=' "$VERSIONS" >"$_tmp" || true
    printf 'rawhide=%s@%s\n' "$REGISTRY" "$_d" >>"$_tmp"
    cat "$_tmp" >"$VERSIONS"
    rm -f "$_tmp"
    printf '[consumer] pinned rawhide %s\n' "$_d" >&2
fi
