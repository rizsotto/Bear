#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Compare the captures of two labeled runs of one target, for example a
# baseline Bear release against the candidate (parity). The comparison runs
# in a container with the in-image cdb-compare; the host only mounts the
# results and reads the exit code.
#
# Usage:
#   tests/dogfooding/compare-labels.sh [--image IMG] [--file NAME] TARGET LABEL_A LABEL_B [-- CDB_COMPARE_FLAGS...]
#
#   --image IMG   image that holds /opt/bear/bin/cdb-compare
#                 (default: bear-dogfood-TARGET:<HEAD short sha>)
#   --file NAME   capture file name inside each label dir
#                 (default: compile_commands.json; determinism runs write
#                 compile_commands.run1.json and compile_commands.run2.json)
#
# Exit: 0 equal, 1 different, 3 harness error (missing files or image).

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

# shellcheck source=tests/dogfooding/internal/lib.sh
. "$HERE/internal/lib.sh"

IMAGE=""
FILE="compile_commands.json"
while [ $# -gt 0 ]; do
    case "$1" in
        --image) shift; [ $# -gt 0 ] || finish ERROR "--image needs a value"; IMAGE="$1" ;;
        --file) shift; [ $# -gt 0 ] || finish ERROR "--file needs a value"; FILE="$1" ;;
        -h|--help) sed -n '4,/^set -eu/{/^#/p}' "$0" >&2; exit 0 ;;
        *) break ;;
    esac
    shift
done
[ $# -ge 3 ] || finish ERROR "usage: compare-labels.sh [--image IMG] [--file NAME] TARGET LABEL_A LABEL_B [-- FLAGS...]"
TARGET="$1"; LABEL_A="$2"; LABEL_B="$3"; shift 3
if [ $# -gt 0 ]; then
    [ "$1" = "--" ] || finish ERROR "unexpected argument: $1 (put cdb-compare flags after --)"
    shift
fi

for v in "$TARGET" "$LABEL_A" "$LABEL_B" "$FILE"; do
    case "$v" in *[!A-Za-z0-9._-]*|.*) finish ERROR "bad name: '$v'" ;; esac
done

require_podman

TARGET_RESULTS="$HERE/results/$TARGET"
for l in "$LABEL_A" "$LABEL_B"; do
    [ -f "$TARGET_RESULTS/$l/$FILE" ] || finish ERROR "missing $TARGET_RESULTS/$l/$FILE"
done

if [ -z "$IMAGE" ]; then
    IMAGE="bear-dogfood-$TARGET:$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
fi
podman image exists "$IMAGE" || finish ERROR "image $IMAGE not found; run tests/dogfooding/run.sh $TARGET first, or pass --image"

REPORT="$TARGET_RESULTS/compare-$LABEL_A-vs-$LABEL_B.txt"
info "comparing $TARGET: $LABEL_A vs $LABEL_B ($FILE) in $IMAGE"
set +e
podman run --rm -v "$TARGET_RESULTS":/results:ro,z "$IMAGE" \
    /opt/bear/bin/cdb-compare compare "$@" "/results/$LABEL_A/$FILE" "/results/$LABEL_B/$FILE" >"$REPORT" 2>&1
RC=$?
set -e
cat "$REPORT" >&2

case "$RC" in
    0) finish PASS "$LABEL_A and $LABEL_B captures are equivalent; report $REPORT" ;;
    1) finish FAIL "$LABEL_A and $LABEL_B captures differ; report $REPORT" ;;
    *) finish ERROR "cdb-compare failed (exit $RC); report $REPORT" ;;
esac
