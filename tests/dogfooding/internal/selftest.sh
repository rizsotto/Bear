#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Dogfooding self-test: demonstrate that the Stage 4 checks catch the plan's
# injected faults - a dropped entry, a duplicated entry, an empty-arguments
# entry, and a corrupted `directory`. This is the demonstrable-fault-catching
# deliverable for the dogfood-invariants / dogfood-replay exit criterion.
#
# It runs INSIDE the base image (no evaluation on the host): on the host it
# builds or reuses bear-dogfood-base:<sha> (the same image run.sh builds; it
# carries /opt/bear/bin/cdb-compare and a compiler), mounts tests/dogfooding
# read-only, and re-runs itself there with --in-container. Inside, it runs the
# image's cdb-compare against tiny, committed fault fixtures under faults/,
# and runs the replay loop (replay-loop.sh, the very same function the
# in-container replay uses) against the bad-directory fixture. Every fault
# MUST be caught (the check must exit non-zero); if any fault slips through,
# the self-test fails.
#
# Usage:
#   tests/dogfooding/internal/selftest.sh
#
# Exit 0 = every fault was caught; exit 1 = a fault was missed; exit 3 =
# harness error (podman, image build).

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"

if [ "${1:-}" != "--in-container" ]; then
    REPO_ROOT="$(cd "$HERE/../../.." && pwd)"
    # shellcheck source=tests/dogfooding/internal/lib.sh
    . "$HERE/lib.sh"
    # The base image pin is the same for every target; take zlib's.
    # shellcheck source=tests/dogfooding/targets/zlib/config.env
    . "$HERE/../targets/zlib/config.env"
    require_podman
    BASE_TAG="bear-dogfood-base:$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
    if ! podman image exists "$BASE_TAG"; then
        preflight_image "$BASE_IMAGE" || finish ERROR "pinned base image unavailable: $BASE_IMAGE"
        ARCHIVE_DIR="$(mktemp -d)"
        trap 'rm -rf "$ARCHIVE_DIR"' EXIT INT TERM
        build_base_image "$ARCHIVE_DIR" "$BASE_IMAGE" "$BASE_TAG"
        rm -rf "$ARCHIVE_DIR"
        trap - EXIT INT TERM
    fi
    info "running the self-test in $BASE_TAG"
    set +e
    podman run --rm -v "$HERE/..":/dogfooding:ro,z "$BASE_TAG" \
        sh /dogfooding/internal/selftest.sh --in-container
    RC=$?
    set -e
    case "$RC" in
        0) finish PASS "every injected fault was caught" ;;
        1) finish FAIL "a fault was not caught (or a control misfired)" ;;
        *) finish ERROR "the self-test did not run (exit $RC)" ;;
    esac
fi

FAULTS="$HERE/../faults"

# shellcheck source=tests/dogfooding/internal/replay-loop.sh
. "$HERE/replay-loop.sh"

CDB_COMPARE="${CDB_COMPARE:-/opt/bear/bin/cdb-compare}"
if [ ! -x "$CDB_COMPARE" ]; then
    printf 'ERROR: cdb-compare not found at %s (run without --in-container)\n' "$CDB_COMPARE" >&2
    exit 3
fi

PASS_COUNT=0
FAIL_COUNT=0

# Assert that a command exits NON-zero (the fault was caught). $1 is a label;
# the rest is the command to run. Its output is shown indented for the log.
assert_caught() {
    _label="$1"
    shift
    if "$@" >/tmp/dogfood-selftest.$$ 2>&1; then
        printf 'MISS  %s (the check exited 0 - the fault was NOT caught)\n' "$_label" >&2
        sed 's/^/      /' /tmp/dogfood-selftest.$$ >&2
        FAIL_COUNT=$((FAIL_COUNT + 1))
    else
        printf 'CAUGHT %s\n' "$_label" >&2
        sed 's/^/      /' /tmp/dogfood-selftest.$$ >&2
        PASS_COUNT=$((PASS_COUNT + 1))
    fi
    rm -f /tmp/dogfood-selftest.$$
}

printf '== dogfooding self-test: faults must be caught ==\n\n' >&2

# 1. Duplicated entry => no-true-duplicates invariant FAILS.
assert_caught "duplicate entry (no-true-duplicates)" \
    "$CDB_COMPARE" invariants --format human "$FAULTS/duplicate.json"
printf '\n' >&2

# 2. Empty arguments => non-empty-arguments invariant FAILS.
assert_caught "empty arguments (non-empty-arguments)" \
    "$CDB_COMPARE" invariants --format human "$FAULTS/empty-arguments.json"
printf '\n' >&2

# 3. Dropped entry => entry-count invariant FAILS (fewer entries than expected).
#    undercount.json has 2 entries; we state 3 expected with 0 tolerance.
assert_caught "dropped entry (entry-count, --expected-objects 3)" \
    "$CDB_COMPARE" invariants --expected-objects 3 --tolerance 0 \
        --format human "$FAULTS/undercount.json"
printf '\n' >&2

# 4. Corrupted directory => replay FAILS (the recorded `directory` does not
#    exist, so the compile can never run from where Bear claims it did).
#    replay_cdb returns non-zero on a real FAIL; assert_caught requires that.
REPLAY_OUT="$(mktemp)"
assert_caught "corrupted directory (replay)" \
    replay_cdb "$CDB_COMPARE" "$FAULTS/bad-directory.json" 1 /nonexistent "$REPLAY_OUT"
rm -f "$REPLAY_OUT"
printf '\n' >&2

# 5. Blank directory => non-empty-directory invariant FAILS (a `cd ""` consumer
#    silently lands in the wrong tree, so the entry is non-replayable).
assert_caught "blank directory (non-empty-directory)" \
    "$CDB_COMPARE" invariants --format human "$FAULTS/blank-directory.json"
printf '\n' >&2

# 6. Control: an honest 2-entry CDB with NO expected-count must PASS invariants
#    (a sanity check that the invariants do not false-fire on a clean input).
if "$CDB_COMPARE" invariants --format human "$FAULTS/undercount.json" >/dev/null 2>&1; then
    printf 'CONTROL OK  honest CDB passes invariants (no false positive)\n' >&2
    PASS_COUNT=$((PASS_COUNT + 1))
else
    printf 'CONTROL FAIL  honest CDB unexpectedly failed invariants\n' >&2
    FAIL_COUNT=$((FAIL_COUNT + 1))
fi
printf '\n' >&2

# 7-9. check-append (dogfood-check-append), with the hooks faked so no build
#      is needed. A one-entry database over a real source and output.
# shellcheck source=tests/dogfooding/internal/check-append.sh
. "$HERE/check-append.sh"
mkdir -p /out /tmp/c1tu
cp "$FAULTS/tu/hello.c" /tmp/c1tu/
: >/tmp/c1tu/hello.o
printf '[\n  {\n    "file": "hello.c",\n    "arguments": [\n      "cc",\n      "-c",\n      "hello.c"\n    ],\n    "directory": "/tmp/c1tu",\n    "output": "hello.o"\n  }\n]\n' >/tmp/c1tu/cdb.json

# Run check_append and require exactly the expected return code. $1 label,
# $2 expected code.
assert_check_append() {
    # Inside `if`, set -e is off for the whole call, as in the build container.
    if check_append "$CDB_COMPARE" /tmp/c1tu/cdb.json /tmp/c1tu/result >/dev/null 2>&1; then
        _aca_rc=0
    else
        _aca_rc=$?
    fi
    if [ "$_aca_rc" -eq "$2" ]; then
        printf 'OK     %s (exit %s)\n' "$1" "$_aca_rc" >&2
        PASS_COUNT=$((PASS_COUNT + 1))
    else
        printf 'MISS   %s (exit %s, want %s)\n' "$1" "$_aca_rc" "$2" >&2
        FAIL_COUNT=$((FAIL_COUNT + 1))
    fi
    sed 's/^/      /' /tmp/c1tu/result >&2
}

# 7. Control: a clean check and a rebuild that keeps the database => PASS.
c1_check() { return 0; }
c1_rerun() { touch /tmp/c1tu/hello.o; cp /tmp/c1tu/cdb.json /out/c1-rerun.json; }
assert_check_append "check-append control (clean database)" 0
printf '\n' >&2

# 8. A rebuild whose append loses the entries => FAIL.
c1_rerun() { touch /tmp/c1tu/hello.o; printf '[]\n' >/out/c1-rerun.json; }
assert_check_append "append lost entries (check-append)" 1
printf '\n' >&2

# 8b. A rebuild that rebuilds the output but never adds the entry back (Bear
#     ignored the new entry) => FAIL. The no-op step passes, the touch step not.
c1_rerun() { touch /tmp/c1tu/hello.o; }
assert_check_append "new entry ignored (check-append)" 1
printf '\n' >&2

# 8c. A rebuild that does not rebuild the touched output tested nothing =>
#     INCONCLUSIVE, though the dropped entry stays missing.
c1_rerun() { :; }
assert_check_append "touched output not rebuilt (check-append)" 2
printf '\n' >&2

# 9. Findings from bear check on a fresh database => FAIL.
c1_check() { echo "fake finding"; return 3; }
c1_rerun() { touch /tmp/c1tu/hello.o; cp /tmp/c1tu/cdb.json /out/c1-rerun.json; }
assert_check_append "check findings (check-append)" 1
printf '\n' >&2

printf '== self-test result: %s checks ok, %s failed ==\n' "$PASS_COUNT" "$FAIL_COUNT" >&2
if [ "$FAIL_COUNT" -gt 0 ]; then
    printf 'SELF-TEST FAILED: a fault was not caught (or a control misfired)\n' >&2
    exit 1
fi
printf 'SELF-TEST PASSED: every injected fault was caught\n' >&2
exit 0
