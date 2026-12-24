#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Release suite: run the self-test, then a fixed set of dogfooding checks, one
# run per area; keep going past failures, and print one table of outcomes.
# Every check runs in containers; this script only reads each run's exit code
# and its OUTCOME line.
#
# Usage:
#   tests/dogfooding/suite.sh [--label L] [--slow] [--metrics]
#
#   --label L   label prefix; each run gets L-<mode> (default: suite-<sha>)
#   --slow      also run the scale targets (ffmpeg, kernel)
#   --metrics   profile bear-driver on the slow runs (rprof)
#
# Exit: 1 if any run FAILed, else 3 if any ERROR, else 2 if any
# INCONCLUSIVE, else 0.

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

# One run per line: TARGET MODE [FLAGS...]. MODE is `default` (the target's
# own gate) or a run.sh flag without the leading dashes; FLAGS are extra run.sh
# flags (e.g. --wrapper) and go into the run's name. Add a line for a new check.
RUNS='
zlib default
curl default
pixman default
zlib determinism
zlib split
curl parse-strace
nasm invariants
openmpi invariants
curl default --wrapper
'
SLOW_RUNS='
ffmpeg invariants
ffmpeg parse-sh
kernel invariants
'

LABEL=""
SLOW=0
METRICS=0
while [ $# -gt 0 ]; do
    case "$1" in
        --label) shift; [ $# -gt 0 ] || { echo "suite: --label needs a value" >&2; exit 3; }; LABEL="$1" ;;
        --label=*) LABEL="${1#--label=}" ;;
        --slow) SLOW=1 ;;
        --metrics) METRICS=1 ;;
        -h|--help) sed -n '4,/^set -eu/{/^#/p}' "$0" >&2; exit 0 ;;
        *) echo "suite: unknown argument: $1" >&2; exit 3 ;;
    esac
    shift
done
[ -n "$LABEL" ] || LABEL="suite-$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
case "$LABEL" in *[!A-Za-z0-9_-]*) echo "suite: label must be [A-Za-z0-9_-]: '$LABEL'" >&2; exit 3 ;; esac

LOG_DIR="$HERE/results/suite/$LABEL"
mkdir -p "$LOG_DIR"
TABLE="$LOG_DIR/summary.txt"
BEAR_COMMIT="$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"
if [ -n "$(git -C "$REPO_ROOT" status --porcelain -- tests/dogfooding 2>/dev/null)" ]; then HARNESS_DIRTY=yes; else HARNESS_DIRTY=no; fi
if [ "$SLOW" -eq 1 ]; then SLOW_WORD=yes; else SLOW_WORD=no; fi
{
    printf 'bear_commit: %s\n' "$BEAR_COMMIT"
    printf 'harness_dirty: %s\n' "$HARNESS_DIRTY"
    printf 'date: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf 'label: %s\n' "$LABEL"
    printf 'slow: %s\n\n' "$SLOW_WORD"
} >"$TABLE"

ANY_FAIL=0; ANY_ERROR=0; ANY_INCONCLUSIVE=0

run_one() {
    _target="$1"; _mode="$2"; _extra="$3"
    # Extra flags name the run too, so `curl default --wrapper` does not
    # overwrite `curl default`: --wrapper => default-wrapper.
    _name="$_mode"
    if [ -n "$_extra" ]; then
        _name="$_mode-$(printf '%s' "$_extra" | sed 's/--//g; s/[^A-Za-z0-9_-]/-/g')"
    fi
    _label="$LABEL-$_name"
    _log="$LOG_DIR/$_target-$_name.log"
    if [ "$_mode" = "default" ]; then _flag=""; else _flag="--$_mode"; fi
    printf '[suite] %s %s (label %s)\n' "$_target" "$_name" "$_label" >&2
    set +e
    # shellcheck disable=SC2086  # _flag and _extra are deliberate word lists
    "$HERE/run.sh" $_flag $_extra --label "$_label" "$_target" >"$_log" 2>&1
    _rc=$?
    set -e
    case "$_rc" in
        0) _outcome=PASS ;;
        1) _outcome=FAIL; ANY_FAIL=1 ;;
        2) _outcome=INCONCLUSIVE; ANY_INCONCLUSIVE=1 ;;
        *) _outcome=ERROR; ANY_ERROR=1 ;;
    esac
    _reason="$(sed -n 's/^\[dogfood\] OUTCOME: [A-Z]* (exit [0-9]*) - //p' "$_log" | tail -n 1)"
    printf '%-8s %-16s %-12s %s\n' "$_target" "$_name" "$_outcome" "${_reason:-see $_log}" >>"$TABLE"
    printf '[suite] -> %s\n' "$_outcome" >&2
}

run_list() {
    _extra="$2"
    printf '%s\n' "$1" | while read -r _t _m _x; do
        [ -n "$_t" ] || continue
        printf '%s %s %s %s\n' "$_t" "$_m" "$_x" "$_extra"
    done
}

# Collect the plan first; run_one must run in this shell to keep the flags.
PLAN="$(run_list "$RUNS" "")"
if [ "$SLOW" -eq 1 ]; then
    if [ "$METRICS" -eq 1 ]; then SLOW_EXTRA="--metrics"; else SLOW_EXTRA=""; fi
    PLAN="$PLAN
$(run_list "$SLOW_RUNS" "$SLOW_EXTRA")"
fi

# The self-test first: fast, no target build, and it proves the checks the
# runs below rely on still catch faults.
printf '[suite] selftest\n' >&2
set +e
"$HERE/internal/selftest.sh" >"$LOG_DIR/selftest.log" 2>&1
_rc=$?
set -e
case "$_rc" in
    0) _outcome=PASS ;;
    1) _outcome=FAIL; ANY_FAIL=1 ;;
    *) _outcome=ERROR; ANY_ERROR=1 ;;
esac
printf '%-8s %-16s %-12s %s\n' "-" "selftest" "$_outcome" "see $LOG_DIR/selftest.log" >>"$TABLE"
printf '[suite] -> %s\n' "$_outcome" >&2

OLD_IFS="$IFS"
IFS='
'
for line in $PLAN; do
    IFS="$OLD_IFS"
    # shellcheck disable=SC2086  # split the line into target, mode, extra
    set -- $line
    _t="$1"; _m="$2"; shift 2
    run_one "$_t" "$_m" "$*"
    IFS='
'
done
IFS="$OLD_IFS"

if [ "$ANY_FAIL" -eq 1 ]; then _suite=FAIL
elif [ "$ANY_ERROR" -eq 1 ]; then _suite=ERROR
elif [ "$ANY_INCONCLUSIVE" -eq 1 ]; then _suite=INCONCLUSIVE
else _suite=PASS; fi
# run.sh reads HEAD per run, so a commit during the suite mixes versions.
_end_commit="$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"
if [ "$_end_commit" != "$BEAR_COMMIT" ]; then
    printf '\nhead_moved: %s -> %s\n' "$BEAR_COMMIT" "$_end_commit" >>"$TABLE"
    echo "suite: ERROR: HEAD moved during the suite ($BEAR_COMMIT -> $_end_commit); do not commit while a suite runs" >&2
    ANY_ERROR=1
    if [ "$ANY_FAIL" -eq 0 ]; then _suite=ERROR; fi
fi
printf '\nsuite_outcome: %s\n' "$_suite" >>"$TABLE"

printf '\n[suite] label %s (logs in %s)\n' "$LABEL" "$LOG_DIR" >&2
printf '%-8s %-16s %-12s %s\n' TARGET MODE OUTCOME REASON >&2
cat "$TABLE" >&2

if [ "$ANY_FAIL" -eq 1 ]; then exit 1; fi
if [ "$ANY_ERROR" -eq 1 ]; then exit 3; fi
if [ "$ANY_INCONCLUSIVE" -eq 1 ]; then exit 2; fi
exit 0
