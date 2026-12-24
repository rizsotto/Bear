#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Consumer test runner. Renders the database shapes from templates/, runs
# the consumer tools of every image in versions.env on them, and writes the
# matrix to results/matrix-<date>.md. Prints the diff against the previous
# committed matrix. Not a gate: exit 0 = it ran, 3 = harness error. See
# README.md.
#
# Usage: tests/consumer/run.sh
#
# Rootless Podman. No Bear: the shapes come from committed templates.
# Nothing is evaluated on the host; it only joins the result files into
# the table. POSIX sh.

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

info() { printf '[consumer] %s\n' "$*" >&2; }
harness_error() {
    printf '[consumer] ERROR: %s\n' "$*" >&2
    exit 3
}

command -v podman >/dev/null 2>&1 || harness_error "podman not found on PATH"
. "$HERE/tools/image.sh"

HARNESS_SHA="$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
# Dirty: the harness, templates or fixture differ from HEAD.
if [ -n "$(cd "$REPO_ROOT" && git status --porcelain -- tests/consumer ":!tests/consumer/results")" ]; then
    DIRTY=yes
else
    DIRTY=no
fi
DATE="$(date +%Y-%m-%d)"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT INT TERM
mkdir -p "$WORK/shapes"

# --- tool images ------------------------------------------------------------

NAMES=""
while IFS='=' read -r _name _image; do
    case "$_name" in ''|'#'*) continue ;; esac
    NAMES="$NAMES $_name"
    _tag="$(tool_image "$_name" "$_image")" || exit 3
    mkdir -p "$WORK/out/$_name"
    printf '%s\n' "$_image" >"$WORK/out/$_name/image"
    printf '%s\n' "$_tag" >"$WORK/out/$_name/tag"
done <"$HERE/versions.env"
[ -n "$NAMES" ] || harness_error "versions.env lists no image"

# --- shapes, rendered from the templates ------------------------------------

set -- $NAMES
info "rendering shapes in $(cat "$WORK/out/$1/tag")"
podman run --rm \
    -v "$HERE/fixture":/fixture:ro,z \
    -v "$HERE/internal":/harness:ro,z \
    -v "$HERE/templates":/templates:ro,z \
    -v "$WORK/shapes":/shapes:z \
    "$(cat "$WORK/out/$1/tag")" sh /harness/render.sh /templates /fixture /shapes </dev/null \
    || harness_error "shape rendering or checks failed"

# --- probes -----------------------------------------------------------------

for _name in $NAMES; do
    info "probing with $_name"
    podman run --rm \
        -v "$HERE/fixture":/fixture:ro,z \
        -v "$HERE/internal":/harness:ro,z \
        -v "$WORK/shapes":/shapes:ro,z \
        -v "$WORK/out/$_name":/out:z \
        "$(cat "$WORK/out/$_name/tag")" sh /harness/probe.sh </dev/null \
        || harness_error "probe failed: $_name"
    [ -s "$WORK/out/$_name/cells.tsv" ] || harness_error "probe wrote no cells: $_name"
done

# --- report -----------------------------------------------------------------

REPORT="$HERE/results/matrix-$DATE.md"
PREVIOUS="$(cd "$REPO_ROOT" && git ls-files 'tests/consumer/results/matrix-*.md' \
    | grep -v "matrix-$DATE.md" | sort | tail -n 1)"
mkdir -p "$HERE/results"
TAB="$(printf '\t')"

{
    printf '# Consumer matrix %s\n\n' "$DATE"
    printf -- '- Harness: commit %s, tests/consumer dirty: %s\n' "$HARNESS_SHA" "$DIRTY"
    for _name in $NAMES; do
        printf -- '- %s: %s\n' "$_name" "$(cat "$WORK/out/$_name/image")"
        sed 's/^/  - /' "$WORK/out/$_name/versions.txt"
    done
    printf '\nCell: clangd provenance/errors, then clang-tidy: ok, fail (an error),\n'
    printf 'skip (no command found, exit 0).\n'
    printf 'Provenance: cdb (entry used), inferred (taken from another entry),\n'
    printf 'fallback (database loaded, no usable entry), none (clangd gave no\n'
    printf 'answer). Errors: ? when clangd did not finish. A ? cell: the image\n'
    printf 'gave no result for that row.\n\n'

    printf 'Shapes (templates/shapes; "Bear" says whether Bear can write it):\n\n'
    printf '| shape | Bear | why |\n|---|---|---|\n'
    while IFS="$TAB" read -r _shape _made _why; do
        printf '| %s | %s | %s |\n' "$_shape" "$_made" "$_why"
    done <"$WORK/shapes/shapes.tsv"
    printf '\n'

    printf '| shape | file |'
    for _name in $NAMES; do printf ' %s |' "$_name"; done
    printf '\n|---|---|'
    for _name in $NAMES; do printf -- '---|'; done
    printf '\n'

    # Rows: every shape and file any image reported, in first-seen order.
    cat "$WORK"/out/*/cells.tsv | cut -f1,2 | awk '!seen[$0]++' \
    | while IFS="$TAB" read -r _shape _file; do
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
