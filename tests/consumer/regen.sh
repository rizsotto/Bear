#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Drift guard for the templates. For each shape Bear can make (the shape's
# "bear" column is not "-"), renders the template and runs `bear parse sh`
# on fixture/build.sh with the shape's options, then prints the diff. It
# never rewrites the templates: when Bear's output changed on purpose, edit
# templates/entries or templates/shapes by hand.
#
# Usage: tests/consumer/regen.sh
#
# Environment: BEAR_IMAGE, the image that has Bear on PATH (default: the
# dogfooding base image of HEAD, bear-dogfood-base:<sha>; run the dogfooding
# tests to build it). This script is the only consumer script that uses
# Bear.
#
# The diff runs in the first tool image of versions.env (built when
# missing); the host only prints the diff files and reads the verdict.
#
# Exit 0 = no differences, 1 = differences, 3 = harness error. POSIX sh.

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

BEAR_IMAGE="${BEAR_IMAGE:-bear-dogfood-base:$(cd "$REPO_ROOT" && git rev-parse --short HEAD)}"
podman image exists "$BEAR_IMAGE" \
    || harness_error "$BEAR_IMAGE not found; run the dogfooding tests or set BEAR_IMAGE"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT INT TERM
mkdir -p "$WORK/templates" "$WORK/bear"

info "rendering templates and running $BEAR_IMAGE"
# Inside: render every shape, then let Bear write each Bear-made shape.
# The `bear` column is word-split on purpose: it is a list of options.
podman run --rm \
    -v "$HERE/fixture":/fixture:ro,z \
    -v "$HERE/internal":/harness:ro,z \
    -v "$HERE/templates":/templates:ro,z \
    -v "$WORK":/work:z \
    "$BEAR_IMAGE" sh -euc '
        sh /harness/render.sh /templates /fixture /work/templates
        cd /tmp
        set -f
        bear --version >/work/bear-version
        grep -v -e "^#" -e "^[[:space:]]*\$" /templates/shapes \
        | while IFS="|" read -r name _ _ _ _ _ _ opts _; do
            name="$(echo $name)"; opts="$(echo $opts)"
            [ "$opts" != - ] || continue
            [ "$opts" != default ] || opts=""
            mkdir -p "/work/bear/$name"
            bear parse sh -C /fixture -i /fixture/build.sh \
                -o "/work/bear/$name/compile_commands.json" --overwrite $opts \
                2>"/work/bear/$name/bear.log" \
                || { cat "/work/bear/$name/bear.log" >&2; exit 3; }
        done
    ' </dev/null || harness_error "rendering or bear failed"

info "Bear: $(cat "$WORK/bear-version")"
[ -n "$(ls "$WORK/bear")" ] || harness_error "no shape is made by Bear"

# The comparison runs in the first tool image (it has diffutils). It writes
# one diff file per shape and a verdict; the host only prints them.
_line="$(grep -v -e '^#' -e '^[[:space:]]*$' "$HERE/versions.env" | head -n 1)"
[ -n "$_line" ] || harness_error "versions.env lists no image"
_tag="$(tool_image "${_line%%=*}" "${_line#*=}")" || exit 3
podman run --rm -v "$WORK":/work:z "$_tag" sh -euc '
    verdict=same
    for dir in /work/bear/*/; do
        name="$(basename "$dir")"
        if diff -u --label "template $name" --label "bear $name" \
                "/work/templates/$name/compile_commands.json" \
                "/work/bear/$name/compile_commands.json" >"/work/$name.diff"; then
            echo "$name same" >>/work/summary
        else
            echo "$name differs" >>/work/summary
            verdict=differs
        fi
    done
    echo "$verdict" >/work/verdict
' </dev/null || harness_error "comparison failed"

while read -r _name _result; do
    info "$_name: $_result"
    [ "$_result" = same ] || cat "$WORK/$_name.diff"
done <"$WORK/summary"
case "$(cat "$WORK/verdict")" in
    same) exit 0 ;;
    differs) exit 1 ;;
    *) harness_error "no verdict" ;;
esac
