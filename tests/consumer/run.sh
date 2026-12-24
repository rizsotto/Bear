#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Consumer test runner. Makes the database shapes once, runs the consumer
# tools of every image in versions.env on them, and writes the matrix to
# results/matrix-<date>.md. Prints the diff against the previous committed
# matrix. Not a gate: exit 0 = it ran, 3 = harness error. See README.md.
#
# Usage: tests/consumer/run.sh
#
# Environment: BEAR_IMAGE overrides the image that makes the shapes
# (default: the dogfooding base image of HEAD, built when missing).
#
# Rootless Podman. Nothing is evaluated on the host; it only joins the
# result files into the table. POSIX sh.

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

# Logging, finish (exit 3 on ERROR), build_base_image.
. "$REPO_ROOT/tests/dogfooding/internal/lib.sh"

harness_error() {
    err "$*"
    exit "$EXIT_ERROR"
}

require_podman

BEAR_SHA="$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
# Dirty: the harness or fixture differ from HEAD (untracked or modified).
if [ -n "$(cd "$REPO_ROOT" && git status --porcelain -- tests/consumer ":!tests/consumer/results")" ]; then
    DIRTY=yes
else
    DIRTY=no
fi
DATE="$(date +%Y-%m-%d)"
# With BEAR_IMAGE set, HEAD says nothing about the Bear that made the shapes.
if [ -n "${BEAR_IMAGE:-}" ]; then
    BEAR_LINE="image $BEAR_IMAGE"
else
    BEAR_LINE="commit $BEAR_SHA, image bear-dogfood-base:$BEAR_SHA"
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT INT TERM
mkdir -p "$WORK/shapes"

# --- shapes, made by Bear in the dogfooding base image ----------------------

BEAR_IMAGE="${BEAR_IMAGE:-bear-dogfood-base:$BEAR_SHA}"
if ! podman image exists "$BEAR_IMAGE"; then
    info "building $BEAR_IMAGE (the dogfooding base image)"
    . "$REPO_ROOT/tests/dogfooding/targets/zlib/config.env"
    mkdir -p "$WORK/archive"
    build_base_image "$WORK/archive" "$BASE_IMAGE" "$BEAR_IMAGE"
fi

info "making shapes with $BEAR_IMAGE"
podman run --rm \
    -v "$HERE/fixture":/fixture:ro,z \
    -v "$HERE/internal":/harness:ro,z \
    -v "$WORK/shapes":/shapes:z \
    "$BEAR_IMAGE" sh /harness/shapes.sh \
    || harness_error "shape generation failed"
BEAR_VERSION="$(podman run --rm "$BEAR_IMAGE" bear --version)"

# --- tool images and probes -------------------------------------------------

NAMES=""
while IFS='=' read -r _name _image; do
    case "$_name" in ''|'#'*) continue ;; esac
    NAMES="$NAMES $_name"
    _digest="${_image##*@sha256:}"
    _tag="bear-consumer-$_name:$(printf '%s' "$_digest" | cut -c1-12)"
    if ! podman image exists "$_tag"; then
        info "building tool image $_tag"
        podman build --build-arg "BASE_IMAGE=$_image" \
            -f "$HERE/tools/Containerfile" -t "$_tag" "$HERE/tools" >&2 \
            || harness_error "tool image build failed: $_name"
    fi
    mkdir -p "$WORK/out/$_name"
    info "probing with $_name"
    podman run --rm \
        -v "$HERE/fixture":/fixture:ro,z \
        -v "$HERE/internal":/harness:ro,z \
        -v "$WORK/shapes":/shapes:ro,z \
        -v "$WORK/out/$_name":/out:z \
        "$_tag" sh /harness/probe.sh </dev/null \
        || harness_error "probe failed: $_name"
    [ -s "$WORK/out/$_name/cells.tsv" ] || harness_error "probe wrote no cells: $_name"
    printf '%s\n' "$_image" >"$WORK/out/$_name/image"
done <"$HERE/versions.env"
[ -n "$NAMES" ] || harness_error "versions.env lists no image"

# --- report -----------------------------------------------------------------

REPORT="$HERE/results/matrix-$DATE.md"
PREVIOUS="$(cd "$REPO_ROOT" && git ls-files 'tests/consumer/results/matrix-*.md' \
    | grep -v "matrix-$DATE.md" | sort | tail -n 1)"
mkdir -p "$HERE/results"

{
    printf '# Consumer matrix %s\n\n' "$DATE"
    printf -- '- Shapes made by Bear: %s (%s)\n' "$BEAR_LINE" "$BEAR_VERSION"
    printf -- '- Harness: commit %s, tests/consumer dirty: %s\n' "$BEAR_SHA" "$DIRTY"
    for _name in $NAMES; do
        printf -- '- %s: %s\n' "$_name" "$(cat "$WORK/out/$_name/image")"
        sed 's/^/  - /' "$WORK/out/$_name/versions.txt"
    done
    printf '\nCell: clangd provenance/errors, then clang-tidy: ok, fail (an error),\n'
    printf 'skip (no command found, exit 0).\n'
    printf 'Provenance: cdb (entry used), inferred (taken from another entry),\n'
    printf 'fallback (database loaded, no usable entry), none (clangd gave no\n'
    printf 'answer). A ? cell: the image gave no result for that row.\n\n'

    printf '| shape | file |'
    for _name in $NAMES; do printf ' %s |' "$_name"; done
    printf '\n|---|---|'
    for _name in $NAMES; do printf -- '---|'; done
    printf '\n'

    # Rows: every shape and file any image reported, in first-seen order.
    cat "$WORK"/out/*/cells.tsv | cut -f1,2 | awk '!seen[$0]++' \
    | while IFS="$(printf '\t')" read -r _shape _file; do
        printf '| %s | %s |' "$_shape" "$_file"
        for _name in $NAMES; do
            awk -F '\t' -v s="$_shape" -v f="$_file" \
                '$1 == s && $2 == f { printf " %s/%s %s |", $3, $4, $5; found = 1 }
                 END { if (!found) printf " ? |" }' \
                "$WORK/out/$_name/cells.tsv"
        done
        printf '\n'
    done
} >"$REPORT"

info "report: ${REPORT#"$REPO_ROOT"/}"
if [ -n "$PREVIOUS" ]; then
    info "diff against $PREVIOUS"
    diff -u "$REPO_ROOT/$PREVIOUS" "$REPORT" || true
else
    cat "$REPORT"
fi
exit 0
