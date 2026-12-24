#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Turn a real build's events into an integration fixture candidate.
#
#   tests/dogfooding/sample-fixture.sh TARGET LABEL [N]
#
# Reads results/TARGET/LABEL/compile_commands.run2.events.json (kept by `run.sh --split`) and
# writes, under results/TARGET/LABEL/fixture/:
#   events.json    N compiler events picked from the file (default 5)
#   expected.json  `bear rewrite --no-local-lookups` on events.json
#
# Selection rule: an event is a compile when its executable is, by path or bare
# name, gcc, g++, cc, c++, clang or clang++ (a version suffix such as gcc-14 is
# fine; distcc, icecc, tcc, cc1, as, ld, make are not) and it has a "-c"
# argument. This skips link steps, -S and -E calls and compile-and-link calls.
# Of the M such events, take every (M/N)-th one, starting with the first, so
# the picks spread over the whole build. The environment of each picked event
# is replaced by {}: it holds a random socket path and is advisory in
# input-events-format. This drops env-derived flags (CPATH and the like), which
# is fine because events.json and expected.json stay consistent with each other.
# The script reads Bear-made events only (it relies on Bear's field order).
#
# expected.json is a golden made by the Bear under test. It freezes today's
# behavior, so it catches regressions only. As a sanity check the script compares
# it with compile_commands.run1.json (the real combined capture of the same
# run) with `cdb-compare compare --intersection`: it fails on differing entries
# or zero matches. Review the files before you copy them anywhere.
#
# Everything runs in the base image (bear-dogfood-base:<HEAD sha>); nothing is
# read or edited on the host. Exit: 0 ok, 1 sanity check failed, 3 harness error.
set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

die() { echo "[sample-fixture] ERROR: $*" >&2; exit 3; }

[ $# -ge 2 ] && [ $# -le 3 ] || die "usage: sample-fixture.sh TARGET LABEL [N]"
TARGET="$1"
LABEL="$2"
N="${3:-5}"
case "$N" in ''|*[!0-9]*|0) die "N must be a positive number, got '$N'" ;; esac
case "$TARGET$LABEL" in *[!A-Za-z0-9._-]*) die "TARGET and LABEL take letters, digits, . _ - only" ;; esac

DIR="$HERE/results/$TARGET/$LABEL"
[ -f "$DIR/compile_commands.run2.events.json" ] || die "$DIR/compile_commands.run2.events.json is missing; run: tests/dogfooding/run.sh --split --label $LABEL $TARGET"
command -v podman >/dev/null 2>&1 || die "podman is required"

BEAR_SHA="$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
IMAGE="bear-dogfood-base:$BEAR_SHA"
podman image exists "$IMAGE" 2>/dev/null ||
    die "image $IMAGE not found; run run.sh once for this commit (it builds the base image)"

rm -rf "$DIR/fixture"
mkdir -p "$DIR/fixture"

podman run --rm -v "$DIR":/results:z -e N="$N" "$IMAGE" sh -c '
    set -eu
    cd /results
    grep -E "^\{\"executable\":\"([^\"]*/)?(gcc|g\+\+|cc|c\+\+|clang|clang\+\+)(-[0-9.]+)?\"," compile_commands.run2.events.json | grep -F "\"-c\"" >fixture/all.json || :
    M=$(wc -l <fixture/all.json)
    [ "$M" -gt 0 ] || { echo "no compiler events in compile_commands.run2.events.json" >&2; exit 3; }
    awk -v n="$N" -v m="$M" "BEGIN { k = int(m / n); if (k < 1) k = 1 } (NR - 1) % k == 0 && c < n { c++; print }" fixture/all.json |
        sed "s/\"environment\":{.*}}\$/\"environment\":{}}/" >fixture/events.json
    rm fixture/all.json
    bear rewrite --no-local-lookups -i fixture/events.json -o fixture/expected.json
    [ -s fixture/expected.json ] || { echo "expected.json is empty" >&2; exit 3; }
    echo "events: $(wc -l <fixture/events.json)  expected entries: $(grep -c "\"file\"" fixture/expected.json || :)  (compiler events in build: $M)"
' || die "sampling failed in the container"

podman run --rm -v "$DIR":/results:ro,z "$IMAGE" sh -c '
    set -u
    out=$(/opt/bear/bin/cdb-compare compare --intersection /results/compile_commands.run1.json /results/fixture/expected.json)
    rc=$?
    echo "$out" >&2
    [ "$rc" -eq 0 ] || exit 1
    case "$out" in *"matched=0 "*) echo "no entry matched the real capture" >&2; exit 1 ;; esac
' || { echo "[sample-fixture] FAIL: expected.json disagrees with the real capture (or nothing matched)" >&2; exit 1; }

echo "[sample-fixture] wrote $DIR/fixture/events.json and expected.json" >&2
