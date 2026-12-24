#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Dogfooding harness entry point. One command spins up a per-project
# throwaway build container, runs the installed release Bear inside it against
# a pinned target, and passes/fails the captured compilation database against a
# committed golden (dogfood-golden-regression).
#
# Two validation modes, selected per-target by VALIDATION in config.env:
#   golden  (zlib): gate the capture against a committed golden CDB.
#   oracle  (curl, pixman): gate the capture against the database the build
#           system itself emits, on the intersection of translation units, via cdb-compare
#           (dogfood-oracle-cmake, dogfood-divergence-report).
#
# The modes below each build+capture once (twice, for determinism, split,
# parse-strace and parse-sh) and SKIP the golden/oracle gate:
#   --determinism   run the build twice and compare the two captures
#                   (dogfood-determinism). PASS iff equivalent; FAIL = real
#                   non-determinism / a race in Bear itself.
#   --split         build once in combined mode and once with `bear intercept`
#                   then `bear rewrite`, and compare (dogfood-split). PASS iff
#                   equivalent; FAIL = the two paths disagree or rewrite failed.
#                   Run 2 keeps its events next to the capture as
#                   compile_commands.run2.events.json (sample-fixture.sh).
#   --parse-strace  build once in combined mode and once under strace -f, read
#                   the log with `bear parse strace`, and compare
#                   (dogfood-parse-strace). PASS iff equivalent.
#   --parse-sh      targets with PARSE_SH_CMD only: build once in combined mode,
#                   and once read the dry run's shell text with `bear parse
#                   sh`, and compare (dogfood-parse-sh). PASS iff equivalent.
#   --invariants    assert structural invariants on the single capture with
#                   cdb-compare (dogfood-invariants): non-empty arguments, no
#                   true duplicates, and entry count within tolerance of the
#                   object files the build produced. PASS iff all hold; FAIL =
#                   a malformed CDB.
#
# Usage:
#   tests/dogfooding/run.sh [--label L] [--rebless] [--keep] [TARGET]
#   tests/dogfooding/run.sh --determinism [--inject-fault] [--label L] [--keep] T
#   tests/dogfooding/run.sh --split [--label L] [--keep] T
#   tests/dogfooding/run.sh --parse-strace [--label L] [--keep] T
#   tests/dogfooding/run.sh --parse-sh [--label L] [--keep] T
#   tests/dogfooding/run.sh --invariants [--label L] [--keep] T
#   tests/dogfooding/run.sh --wrapper [--label L] [--keep] T
#   tests/dogfooding/run.sh --metrics [--invariants] [--label L] T  # + rprof profile
#   tests/dogfooding/internal/selftest.sh  # base image only: prove the checks catch faults
#
#   --label L       name the per-run results subdirectory (default: local)
#   --rebless       regenerate the committed golden from this run instead of
#                   gating against it (dogfood-golden-rebless; golden targets only)
#   --determinism   run the build twice and compare the two captures
#                   (dogfood-determinism); skips the golden/oracle gate
#   --invariants    assert structural invariants on one capture (dogfood-invariants)
#   --metrics       additionally profile bear-driver's CPU/memory with rprof and
#                   keep the full JSONL at results/<target>/<label>/metrics.jsonl
#                   (dogfood-metrics-collect); layers on any mode, or stands alone
#                   on a gate-less target. View/compare later with `rprof view`.
#   --wrapper       use Bear's wrapper mechanism instead of preload
#                   (dogfood-wrapper): Bear's options get
#                   --set intercept.mode=wrapper, and the configure step runs
#                   under Bear too. Layers on any mode except --parse-strace and
#                   --parse-sh; not for a target whose configure step exports.
#   --inject-fault  with --determinism, perturb the SECOND build with an extra
#                   compiler flag so the captures legitimately diverge - a
#                   self-test that the determinism check catches a fault
#   --keep          keep the throwaway container(s) and scratch instead of removing
#   TARGET          one of zlib, curl, pixman, nasm, openmpi, ffmpeg, kernel (default: zlib)
#
# Outcomes / exit codes (dogfood-build-failure-taxonomy):
#   PASS=0  FAIL=1  INCONCLUSIVE=2  ERROR=3
# Runtime model: the orchestrator is POSIX sh on the host, each target runs in
# its own per-project throwaway rootless Podman container.

set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

# shellcheck source=tests/dogfooding/internal/lib.sh
. "$HERE/internal/lib.sh"

# --- argument parsing --------------------------------------------------------

RUN_FLAGS="$*"
LABEL="local"
REBLESS=0
KEEP=0
DETERMINISM=0
SPLIT=0
PARSE_STRACE=0
PARSE_SH=0
INJECT_FAULT=0
INVARIANTS=0
METRICS=0
WRAPPER=0
TARGET=""

while [ $# -gt 0 ]; do
    case "$1" in
        --label) shift; [ $# -gt 0 ] || finish ERROR "--label needs a value"; LABEL="$1" ;;
        --label=*) LABEL="${1#--label=}" ;;
        --rebless) REBLESS=1 ;;
        --determinism) DETERMINISM=1 ;;
        --split) SPLIT=1 ;;
        --parse-strace) PARSE_STRACE=1 ;;
        --parse-sh) PARSE_SH=1 ;;
        --inject-fault) INJECT_FAULT=1 ;;
        --invariants) INVARIANTS=1 ;;
        --metrics) METRICS=1 ;;
        --wrapper) WRAPPER=1 ;;
        --keep) KEEP=1 ;;
        -h|--help)
            sed -n '4,/^set -eu/{/^#/p}' "$HERE/run.sh" >&2
            exit 0 ;;
        --*) finish ERROR "unknown option: $1" ;;
        *)
            if [ -n "$TARGET" ]; then finish ERROR "only one target supported, got extra: $1"; fi
            TARGET="$1" ;;
    esac
    shift
done
[ -n "$TARGET" ] || TARGET="zlib"

# --determinism, --split, --parse-strace, --parse-sh and --invariants are each
# a standalone check that builds+captures once (or twice, for determinism) and
# SKIPS the golden/oracle gate. They are mutually exclusive with each other and
# with --rebless (no golden is involved). --inject-fault is a self-test of
# --determinism only.
MODE_COUNT=$((DETERMINISM + SPLIT + PARSE_STRACE + PARSE_SH + INVARIANTS))
if [ "$MODE_COUNT" -gt 1 ]; then
    finish ERROR "--determinism, --split, --parse-strace, --parse-sh, and --invariants are mutually exclusive"
fi
if [ "$MODE_COUNT" -ge 1 ] && [ "$REBLESS" -eq 1 ]; then
    finish ERROR "--rebless applies only to the default golden gate, not the on-demand checks"
fi
if [ "$INJECT_FAULT" -eq 1 ] && [ "$DETERMINISM" -eq 0 ]; then
    finish ERROR "--inject-fault is only meaningful with --determinism"
fi

# Both values become path segments and a container-name segment; reject anything
# that could traverse out of the harness tree or break a podman name.
case "$TARGET" in *[!A-Za-z0-9_-]*) finish ERROR "target must be [A-Za-z0-9_-]: '$TARGET'" ;; esac
case "$LABEL"  in *[!A-Za-z0-9_-]*) finish ERROR "label must be [A-Za-z0-9_-]: '$LABEL'" ;; esac

TARGET_DIR="$HERE/targets/$TARGET"
[ -d "$TARGET_DIR" ] || finish ERROR "unknown target '$TARGET' (no $TARGET_DIR)"

# shellcheck source=tests/dogfooding/targets/zlib/config.env
# Optional target fields must come from config.env, never from the caller's
# environment.
unset BEAR_ARGS TARGET_FINISH_CMD PARSE_SH_CMD
. "$TARGET_DIR/config.env"

# Per-target validation selector. zlib's config predates this selector and omits
# it, so golden is the default; curl and pixman set oracle. Large scale-check targets (the
# kernel, ffmpeg) set `none`: they have no committed golden and no build-system oracle
# (unverifiable at scale), so they are only run with the
# target-agnostic checks (--invariants/--determinism/...).
VALIDATION="${VALIDATION:-golden}"
case "$VALIDATION" in
    golden|oracle|none) ;;
    *) finish ERROR "VALIDATION must be golden, oracle, or none, got '$VALIDATION'" ;;
esac

# --wrapper runs the configure step under Bear in `sh -c` (wrapper_prepare), so
# an export there would not reach the build; strace and parse sh do not build
# under Bear, so the wrappers would be missing or meaningless.
if [ "$WRAPPER" -eq 1 ]; then
    if [ "$PARSE_STRACE" -eq 1 ] || [ "$PARSE_SH" -eq 1 ]; then
        finish ERROR "--wrapper does not apply to --parse-strace or --parse-sh (they do not build under Bear)"
    fi
    case "$TARGET_PREPARE_CMD" in
        *export\ *) finish ERROR "--wrapper needs a TARGET_PREPARE_CMD without exports ($TARGET runs: $TARGET_PREPARE_CMD)" ;;
    esac
fi
if [ "$PARSE_SH" -eq 1 ] && [ -z "${PARSE_SH_CMD:-}" ]; then
    finish ERROR "--parse-sh needs a target with PARSE_SH_CMD in config.env (a dry run of its build)"
fi

# A VALIDATION=none target has no default gate; a no-mode run cannot do anything
# meaningful, so direct the caller to an on-demand check rather than failing later
# on a missing golden.
if [ "$MODE_COUNT" -eq 0 ] && [ "$VALIDATION" = "none" ] && [ "$METRICS" -eq 0 ]; then
    finish ERROR "target '$TARGET' has no golden/oracle gate; run it with a check flag (--invariants, --determinism, --split, --parse-strace, ...) or --metrics"
fi

RUN_MODE=default
[ "$REBLESS" -eq 1 ] && RUN_MODE=rebless
[ "$DETERMINISM" -eq 1 ] && RUN_MODE=determinism
[ "$SPLIT" -eq 1 ] && RUN_MODE=split
[ "$PARSE_STRACE" -eq 1 ] && RUN_MODE=parse-strace
[ "$PARSE_SH" -eq 1 ] && RUN_MODE=parse-sh
[ "$INVARIANTS" -eq 1 ] && RUN_MODE=invariants

GOLDEN="$HERE/goldens/$TARGET/compile_commands.json"
RESULTS_DIR="$HERE/results/$TARGET/$LABEL"
mkdir -p "$RESULTS_DIR"
rm -f "$RESULTS_DIR/run-info"

# rprof metrics artifact path, set only when --metrics is given (dogfood-metrics-
# collect). Passed as the 6th arg to build_and_capture, which wraps the build
# with rprof and copies the full JSONL here for `rprof view` later. --metrics is
# an additive modifier: it layers on any mode, and on a gate-less target with no
# check mode it stands alone as a profiled build (the metrics ARE the output).
if [ "$METRICS" -eq 1 ]; then METRICS_DEST="$RESULTS_DIR/metrics.jsonl"; else METRICS_DEST=""; fi

# Image / container names derived from the Bear commit under test, so a stale
# cached image is never silently reused for a different Bear.
BEAR_SHA="$(cd "$REPO_ROOT" && git rev-parse --short HEAD)"
BASE_TAG="bear-dogfood-base:$BEAR_SHA"
TARGET_TAG="bear-dogfood-$TARGET:$BEAR_SHA"
CONTAINER="bear-dogfood-$TARGET-$LABEL-$$"
# Determinism runs the build twice, in two distinct fresh containers.
CONTAINER2="bear-dogfood-$TARGET-$LABEL-$$-2"

info "target=$TARGET label=$LABEL bear=$BEAR_SHA rebless=$REBLESS determinism=$DETERMINISM split=$SPLIT parse_strace=$PARSE_STRACE parse_sh=$PARSE_SH wrapper=$WRAPPER invariants=$INVARIANTS inject_fault=$INJECT_FAULT keep=$KEEP"

# Cleanup of the throwaway container(s) unless --keep. Cached images are left in
# place (mentioned in the final report); the harness only removes what it spun
# up per run.
cleanup() {
    if [ "$KEEP" -eq 1 ]; then
        info "--keep: leaving container(s) $CONTAINER $CONTAINER2 in place"
    else
        rm_container "$CONTAINER"
        rm_container "$CONTAINER2"
    fi
}
trap cleanup EXIT INT TERM

# === STEP 1: PREFLIGHT (dogfood-preflight) ===================================
# Fail fast with a clear diagnostic BEFORE creating any scratch, so a run never
# starts only to leave a torn container behind.

require_podman

preflight_disk "$MIN_FREE_KIB" || finish ERROR "disk preflight failed"
preflight_image "$BASE_IMAGE"  || finish ERROR "pinned base image unavailable: $BASE_IMAGE"

# The comparator (cdb-compare) ships inside the target image and every gate runs
# it there via cdb_compare (dogfood-run-containerized), so there is no host
# binary to preflight - a missing/broken image is already caught by the base and
# target image builds below.

# --rebless has no meaning for an oracle target (there is no committed golden;
# the reference is the build system's own database, regenerated each run).
if [ "$VALIDATION" = "oracle" ] && [ "$REBLESS" -eq 1 ]; then
    finish ERROR "--rebless applies only to golden targets; $TARGET validates against the build system's own database"
fi

# === STEP 2: BUILD BASE IMAGE (dogfood-run-containerized) =====================
# Build Bear-under-test inside the base image from a 'git archive HEAD' context
# (committed files ONLY; the dirty working tree, uncommitted scratch, target/
# never reach the image). A failure here is ERROR (harness / Bear build).

ARCHIVE_DIR="$(mktemp -d)"
cleanup_archive() { rm -rf "$ARCHIVE_DIR"; }
# Chain archive cleanup onto the container cleanup.
trap 'cleanup; cleanup_archive' EXIT INT TERM

build_base_image "$ARCHIVE_DIR" "$BASE_IMAGE" "$BASE_TAG"
cleanup_archive
trap cleanup EXIT INT TERM

# === STEP 3: BUILD TARGET IMAGE ==============================================
# FROM the locally-built base. dnf/curl/sha/network failures here are the
# target's own infra -> INCONCLUSIVE. A failure resolving the base would be
# ERROR, but step 2 just produced it, so a failure here is target infra.

# Each target pins its source under its own <NAME>_URL / <NAME>_SHA256 variables
# in config.env; the Containerfiles consume them with the shared SRC_DIR. Pass
# every such variable config.env defines (read from the file, not the caller's
# environment), so a target only ever sees its own build-args.
info "building target image $TARGET_TAG"
set -- --build-arg "BASE_TAG=$BASE_TAG" --build-arg "SRC_DIR=$SRC_DIR"
for _var in $(sed -n -e 's/^\([A-Z][A-Z0-9_]*_URL\)=.*/\1/p' -e 's/^\([A-Z][A-Z0-9_]*_SHA256\)=.*/\1/p' "$TARGET_DIR/config.env"); do
    eval "_val=\${$_var:-}"
    [ -n "$_val" ] && set -- "$@" --build-arg "$_var=$_val"
done
if ! podman build "$@" \
        -f "$TARGET_DIR/Containerfile" \
        -t "$TARGET_TAG" \
        "$TARGET_DIR" >&2; then
    finish INCONCLUSIVE "target image build failed (source fetch / sha / network / deps)"
fi

# === STEP 4: NON-EMPTY-CAPTURE SMOKE =========================================
# (dogfood-preflight + dogfood-run-containerized) Before the real build, prove
# interception actually works: a wrong libexec/INTERCEPT_LIBDIR layout makes
# Bear run yet capture nothing. Empty capture => ERROR.
#
# Also prove Bear reads the configuration the target means: at the image's
# working directory (where the build starts), `bear config show` must name no
# file when BEAR_ARGS has no --config/-c option, so a stray bear.yml found by
# walking up (or in ~/.config) cannot change the capture silently; with one it
# must name the file given with --config. Both verdicts are decided in the
# container; the host only reads the verdict words.

info "smoke: verifying Bear captures a trivial compile and reads the intended configuration"
SMOKE_OUT="$(podman run --rm --systemd=always --env "BEAR_ARGS=${BEAR_ARGS:-}" "$TARGET_TAG" sh -c '
    first="$(bear $BEAR_ARGS config show 2>&1 | head -n 1)"
    case " $BEAR_ARGS" in
    *" --config "*|*" --config="*|*" -c "*)
        case "$first" in *"named with --config"*) echo CONFIG_OK ;; *) echo "CONFIG_BAD $first" ;; esac ;;
    *)
        case "$first" in "# file: none"*) echo CONFIG_OK ;; *) echo "CONFIG_BAD $first" ;; esac ;;
    esac
    d="$(mktemp -d)"
    cd "$d"
    printf "int main(void){return 0;}\n" > smoke.c
    bear --output cc.json -- gcc -c smoke.c -o smoke.o >/dev/null 2>&1
    if grep -q smoke.c cc.json 2>/dev/null; then echo SMOKE_OK; else echo SMOKE_EMPTY; fi
' 2>/dev/null)" || SMOKE_OUT=""

case "$SMOKE_OUT" in
    *SMOKE_OK*) info "smoke: capture OK" ;;
    *)
        err "smoke capture empty or missing smoke.c"
        err "diagnostic: libexec/INTERCEPT_LIBDIR mismatch: Bear ran but captured nothing"
        finish ERROR "non-empty-capture smoke failed (interception not working)"
        ;;
esac
case "$SMOKE_OUT" in
    *CONFIG_OK*) info "smoke: configuration OK" ;;
    *)
        err "unexpected configuration: $(printf '%s\n' "$SMOKE_OUT" | sed -n 's/^CONFIG_BAD //p')"
        finish ERROR "Bear did not read the intended configuration (stray bear.yml, or BEAR_ARGS not honored)"
        ;;
esac

# === WRAPPER MECHANISM (dogfood-wrapper) =====================================
# Every run uses the preload mechanism unless --wrapper is given. The smoke
# step above already ran with the target's own options.
if [ "$WRAPPER" -eq 1 ]; then
    BEAR_ARGS="${BEAR_ARGS:-} --set intercept.mode=wrapper"
    TARGET_PREPARE_CMD="$(wrapper_prepare)"
    info "wrapper mechanism: configure runs as: $TARGET_PREPARE_CMD"
fi

# === STEP 5 (determinism): TWO REAL RUNS + COMPARE (dogfood-determinism) ======
# Target-agnostic self-check: run the SAME target's build twice in two
# fresh throwaway containers off the same pinned image, capture Bear's database
# from each, and compare the two captures. The fixed build paths (/src, /build)
# make the two captures multiset-equivalent, and cdb-compare is order-
# independent, so build parallelism is fine - NO normalization flags are needed.
# The build is its own reference: no golden, no oracle.
#
# PASS iff the two captures are equivalent. FAIL means real non-determinism / a
# race in Bear itself (the diff is saved). Either build failing for its own
# reasons is INCONCLUSIVE; infra/empty-capture is ERROR. All of that taxonomy
# lives in build_and_capture (lib.sh).
#
# --inject-fault is the self-test: it perturbs the SECOND build with an extra
# compiler flag (INJECT_CFLAGS, threaded into the build by config.env) so the
# two captures legitimately diverge and the check is shown to FAIL. We do NOT
# edit captured JSON by hand; the fault is a real, different second build.

# Two fresh containers off the same image, two captures, one comparison
# (no normalization unless a caller names one). Shared by --determinism
# (combined vs combined), --split (intercept+rewrite, dogfood-split), --parse-strace
# (strace+parse, dogfood-parse-strace) and --parse-sh (dry run+parse sh,
# dogfood-parse-sh). With --metrics, run 2 profiles only its Bear step
# (intercept, or the parse), so its profile is not comparable. The second
# run's mode and INJECT_CFLAGS vary; the build-failure taxonomy lives in
# build_and_capture.
#   $1  capture mode of run 2      $2  INJECT_CFLAGS for run 2
#   $3  check name (artifact prefix: <name>-diff.txt)
#   $4  PASS reason                $5  FAIL reason
#   $6  optional cdb-compare normalization flags (a documented, named
#       difference between the two paths; empty for none)
two_runs_compare() {
    _trc_norm="${6:-}"
    RUN1="$RESULTS_DIR/compile_commands.run1.json"
    RUN2="$RESULTS_DIR/compile_commands.run2.json"
    if [ "$METRICS" -eq 1 ]; then M1="$RESULTS_DIR/metrics.run1.jsonl"; M2="$RESULTS_DIR/metrics.run2.jsonl"; else M1=""; M2=""; fi

    info "$3 run 1/2: combined (container $CONTAINER)"
    build_and_capture "$CONTAINER" "$RUN1" "$RESULTS_DIR/build.run1.log" "" "" "$M1" combined
    info "$3 run 2/2: $1 (container $CONTAINER2)"
    build_and_capture "$CONTAINER2" "$RUN2" "$RESULTS_DIR/build.run2.log" "$2" "" "$M2" "$1"

    DIFF_HUMAN="$RESULTS_DIR/$3-diff.txt"
    DIFF_JSON="$RESULTS_DIR/$3-diff.json"

    info "comparing the two captures (cdb-compare compare ${_trc_norm:-with no normalization})"
    set +e
    # shellcheck disable=SC2086  # _trc_norm is a deliberate word list
    cdb_compare compare $_trc_norm "/results/${RUN1##*/}" "/results/${RUN2##*/}" >"$DIFF_HUMAN" 2>&1
    TWO_RC=$?
    set -e
    cat "$DIFF_HUMAN" >&2
    if [ "$TWO_RC" -eq 0 ]; then
        finish PASS "$4"
    elif [ "$TWO_RC" -ne 1 ]; then
        finish ERROR "cdb-compare did not run (exit $TWO_RC); see $DIFF_HUMAN"
    else
        # shellcheck disable=SC2086
        cdb_compare compare $_trc_norm --format json "/results/${RUN1##*/}" "/results/${RUN2##*/}" >"$DIFF_JSON" 2>&1 || true
        err "the two captures differ; diffs saved to $DIFF_HUMAN and $DIFF_JSON"
        finish FAIL "$5 - see $DIFF_HUMAN"
    fi
}

if [ "$DETERMINISM" -eq 1 ]; then
    INJECT2=""
    if [ "$INJECT_FAULT" -eq 1 ]; then
        # A perturbing extra macro definition. config.env threads INJECT_CFLAGS
        # into the second build's compiler flags, so this lands in the recorded
        # arguments and makes run2 genuinely differ from run1.
        INJECT2="-DBEAR_DOGFOOD_INJECTED_FAULT=1"
        warn "inject-fault: second build perturbed with INJECT_CFLAGS='$INJECT2'"
    fi
    two_runs_compare combined "$INJECT2" determinism \
        "the two captures are equivalent (no non-determinism)" \
        "captures differ across two identical builds (Bear non-determinism)"
fi

# === STEP 5 (split): COMBINED VS INTERCEPT + REWRITE (dogfood-split) ==========
# Requirement input-events-format: recording events with `bear intercept` and
# turning them into a database with `bear rewrite` gives the same database as
# combined mode. Two fresh containers, no normalization. FAIL = the two paths
# disagree, or `bear rewrite` failed on the events.

if [ "$SPLIT" -eq 1 ]; then
    two_runs_compare split "" split \
        "intercept + rewrite gives the same database as combined mode" \
        "intercept + rewrite gives a different database than combined mode"
fi

# === STEP 5 (parse-strace): COMBINED VS STRACE + PARSE (dogfood-parse-strace) ===
# The build recorded with the man page's strace recipe and read back with
# `bear parse strace` must give the same database as combined mode. Two fresh
# containers, no normalization. FAIL = they disagree, or parse strace failed.

if [ "$PARSE_STRACE" -eq 1 ]; then
    two_runs_compare parse-strace "" parse-strace \
        "strace + parse gives the same database as combined mode" \
        "strace + parse gives a different database than combined mode"
fi

# === STEP 5 (parse-sh): COMBINED VS DRY RUN + PARSE SH (dogfood-parse-sh) ====
# A dry run's shell text read with `bear parse sh` must give the same database
# as combined mode. Two fresh containers. One named normalization: parse sh
# keeps a bare compiler name as written ("Bare names stay bare",
# input-shell-text) where combined mode records the executed path.

if [ "$PARSE_SH" -eq 1 ]; then
    two_runs_compare parse-sh "" parse-sh \
        "dry run + parse sh gives the same database as combined mode" \
        "dry run + parse sh gives a different database than combined mode" \
        "--substitute-compiler cc"
fi

# === STEP 5 (invariants): ONE BUILD + STRUCTURAL INVARIANTS (dogfood-invariants)
# Build+capture once, then assert structural invariants on the single capture
# with the image's cdb-compare (via cdb_compare), and gate on its exit code. No
# golden, no oracle. The checks: non-empty-arguments and no-true-duplicates
# (always), plus entry-count against the number of object files the build
# actually produced (opt-in via --expected-objects).
#
# The object count is taken IN the container before teardown by a per-target
# OBJECT_COUNT_CMD (config.env): curl uses the default `find $OBJECTS_DIR -name
# '*.o' | wc -l` (its CMake objects persist), zlib counts make's dependency
# graph (`make -Bn`) because its in-tree build deletes its PIC objects. The
# count is written to /out/object_count, pulled out, and fed to
# --expected-objects with a per-target --tolerance band (OBJECT_TOLERANCE_PCT)
# so a stray build-system .o does not false-fail.
#
# PASS = invariants hold; FAIL = Bear produced a malformed CDB; build failure
# is INCONCLUSIVE and infra is ERROR (both handled in build_and_capture).

if [ "$INVARIANTS" -eq 1 ]; then
    FRESH="$RESULTS_DIR/compile_commands.json"
    BUILD_LOG="$RESULTS_DIR/build.log"
    OBJECTS_DIR="${OBJECTS_DIR:?config.env must set OBJECTS_DIR for invariants mode}"
    OBJ_TOL="${OBJECT_TOLERANCE_PCT:-10}"

    # Post-build step: count the object files the build PRODUCED and write the
    # number to /out/object_count. The instrument is per-target (OBJECT_COUNT_CMD
    # in config.env) because "objects produced" is not always "*.o files still on
    # disk": curl's CMake leaves every object under /build, so a `find` is exact
    # (the default below), but zlib's in-tree make deletes its PIC objects under
    # objs/ at link time, so a post-build find undercounts ~2x. zlib therefore
    # overrides OBJECT_COUNT_CMD to count make's own dependency graph
    # (`make -Bn`), a build-system-native, cleanup-independent, Bear-independent
    # count of produced objects. Default: count surviving *.o under OBJECTS_DIR.
    OBJECT_COUNT_CMD="${OBJECT_COUNT_CMD:-find \"$OBJECTS_DIR\" -name '*.o' 2>/dev/null | wc -l}"
    INV_POST="{ $OBJECT_COUNT_CMD ; } > /out/object_count 2>/dev/null"

    build_and_capture "$CONTAINER" "$FRESH" "$BUILD_LOG" "" "$INV_POST" "$METRICS_DEST"

    OBJ_COUNT_FILE="$RESULTS_DIR/object_count"
    if ! podman cp "$CONTAINER:/out/object_count" "$OBJ_COUNT_FILE" >&2; then
        finish ERROR "could not copy object_count out of the container"
    fi
    OBJ_COUNT="$(tr -d ' \n\r\t' < "$OBJ_COUNT_FILE")"
    # ENTRY_COUNT was counted in the container by build_and_capture.
    # The entry-count cross-check is opt-in and DEGRADES GRACEFULLY: the
    # always-on structural invariants (non-empty-arguments, no-true-duplicates)
    # must not be blocked just because a per-target object-count instrument could
    # not produce a number (some large build systems make an independent compile
    # count genuinely hard - the kernel's recursive Kbuild, for one). When the
    # count is missing/zero, warn and skip only entry-count; still run the rest.
    case "$OBJ_COUNT" in
        ''|*[!0-9]*|0)
            warn "object count unavailable ('$OBJ_COUNT') from OBJECT_COUNT_CMD; skipping the entry-count cross-check (structural invariants still run)"
            COUNT_ARGS=""
            OBJ_COUNT="unavailable" ;;
        *)
            COUNT_ARGS="--expected-objects $OBJ_COUNT --tolerance $OBJ_TOL" ;;
    esac
    info "invariants: object_count=$OBJ_COUNT entry_count=$ENTRY_COUNT tolerance=${OBJ_TOL}%"

    REPORT="$RESULTS_DIR/invariants-report.txt"
    info "asserting structural invariants (cdb-compare invariants)"
    set +e
    # shellcheck disable=SC2086  # COUNT_ARGS is a deliberate word list (may be empty)
    cdb_compare invariants --drop-dependency-flags $COUNT_ARGS \
        --format human "/results/${FRESH##*/}" >"$REPORT" 2>&1
    INV_RC=$?
    set -e
    cat "$REPORT" >&2

    case "$INV_RC" in
        0) finish PASS "structural invariants hold (entries=$ENTRY_COUNT objects=$OBJ_COUNT); see $REPORT" ;;
        1) err "an invariant failed; see $REPORT"
           finish FAIL "Bear produced a malformed CDB (invariant violated) - see $REPORT" ;;
        *) finish ERROR "cdb-compare invariants failed to run (exit $INV_RC); see $REPORT" ;;
    esac
fi

# === STEP 5 (metrics-only): PROFILED BUILD ON A GATE-LESS TARGET ==============
# --metrics with no check mode on a VALIDATION=none target: a profiled
# build+capture whose deliverable is the rprof artifact (kept whole for
# `rprof view`). Reachable only with --metrics, since the no-mode guard above
# rejects a gate-less target otherwise.
if [ "$MODE_COUNT" -eq 0 ] && [ "$VALIDATION" = "none" ]; then
    FRESH="$RESULTS_DIR/compile_commands.json"
    build_and_capture "$CONTAINER" "$FRESH" "$RESULTS_DIR/build.log" "" "" "$METRICS_DEST"
    finish PASS "metrics-only run: $ENTRY_COUNT entries captured; rprof metrics at $METRICS_DEST"
fi

# === STEP 5: REAL RUN (dogfood-run-containerized + dogfood-fixed-paths) =======
# Run the real build wrapped by Bear at fixed path /src. Configure/make failure
# => INCONCLUSIVE (target's own reasons). Empty captured CDB => ERROR. The
# build-and-capture body is shared with the determinism path (lib.sh).

FRESH="$RESULTS_DIR/compile_commands.json"
BUILD_LOG="$RESULTS_DIR/build.log"

build_and_capture "$CONTAINER" "$FRESH" "$BUILD_LOG" "" "" "$METRICS_DEST"

# For oracle targets, also pull the build system's own database (the reference
# oracle the in-container build wrote to /out/oracle.json).
ORACLE="$RESULTS_DIR/oracle.json"
if [ "$VALIDATION" = "oracle" ]; then
    if ! podman cp "$CONTAINER:/out/oracle.json" "$ORACLE" >&2; then
        finish ERROR "could not copy oracle.json (the build system's database) out of the container"
    fi
    # An empty oracle is caught by the gate's matched=0 guard below (ERROR);
    # no evaluation of the database happens on the host.
    info "captured oracle CDB: $ORACLE"
fi

# === STEP 6: GATE ============================================================
# Dispatch on the per-target validation selector: oracle (curl, pixman) or
# golden (zlib).

if [ "$VALIDATION" = "oracle" ]; then
    # --- oracle gate (dogfood-oracle-cmake, dogfood-divergence-report) -------
    # cdb-compare does the whole comparison; no jq, no allow-list file:
    #   --output-from-o         match TUs by absolute object path (directory + the
    #                           -o argument), so the two producers' differing
    #                           `output` encodings align and a source compiled
    #                           into several targets stays distinct.
    #   --drop-dependency-flags drop the benign `-M*` depfile flags the make-time
    #                           command carries but CMake's configure-time export
    #                           omits (the only difference on matched TUs). A
    #                           no-op for Meson, whose export carries them.
    #   --substitute-compiler   absorb any compiler-driver path difference.
    #   --intersection          gate on matched-but-differing TUs only; entries on
    #                           just one side are advisory extras (the divergence
    #                           report), never a failure.
    # Exit 0 = matched TUs equivalent (PASS); 1 = real divergence OR a load error.
    REPORT="$RESULTS_DIR/oracle-report.txt"
    REPORT_JSON="$RESULTS_DIR/oracle-compare.json"
    NORM_FLAGS="--substitute-compiler cc --output-from-o --drop-dependency-flags"

    info "comparing Bear vs the build system's database on the TU intersection (cdb-compare)"
    set +e
    # shellcheck disable=SC2086  # NORM_FLAGS is a deliberate word list
    cdb_compare compare --intersection $NORM_FLAGS "/results/${FRESH##*/}" "/results/${ORACLE##*/}" >"$REPORT" 2>&1
    ORACLE_RC=$?
    # Archive a machine-readable copy of the three-set report (same normalization).
    # shellcheck disable=SC2086
    cdb_compare compare $NORM_FLAGS --format json "/results/${FRESH##*/}" "/results/${ORACLE##*/}" >"$REPORT_JSON" 2>/dev/null
    set -e

    # The `summary:` line is printed only when cdb-compare ran to completion in
    # --intersection mode; its absence means a load/parse error (cdb-compare exits
    # 1 for that too), so treat a missing summary as an infra ERROR, not a FAIL.
    SUMMARY="$(sed -n 's/^summary: //p' "$REPORT")"
    if [ -z "$SUMMARY" ]; then
        finish ERROR "cdb-compare did not produce an oracle comparison; see $REPORT"
    fi
    info "oracle: $SUMMARY"
    info "full divergence report: $REPORT (machine-readable: $REPORT_JSON)"

    # Non-vacuity / coverage floor: a zero-matched intersection compared nothing
    # (matching broken, or the inputs share no TUs) and must not pass. cdb-compare
    # also enforces this under --intersection; this guard is kept as a harmless backstop.
    MATCHED="$(printf '%s' "$SUMMARY" | sed -n 's/^matched=\([0-9]*\) .*/\1/p')"
    if [ -z "$MATCHED" ] || [ "$MATCHED" -eq 0 ]; then
        finish ERROR "oracle matched 0 translation units - nothing was compared (matching broken?); see $REPORT"
    fi

    case "$ORACLE_RC" in
        0) finish PASS "matched TUs equivalent to the build system's own database ($SUMMARY)" ;;
        1) err "oracle mismatch: matched TUs diverge from the build system's database"
           err "see the 'matched but differing' section of $REPORT (and $REPORT_JSON)"
           finish FAIL "oracle mismatch - matched TUs differ from the build system's own database; see $REPORT" ;;
        *) finish ERROR "cdb-compare failed during the oracle comparison (exit $ORACLE_RC); see $REPORT" ;;
    esac
fi

# === STEP 6 (golden): GATE (dogfood-golden-regression) =======================
# The image's cdb-compare (via cdb_compare) gates the fresh CDB against the
# committed golden. On --rebless, write the golden instead (dogfood-golden-rebless).
#
# Per the resolved decision, no normalization flags are used: the same pinned
# image and fixed /src path make the raw multiset reproducible. If a benign
# compiler-path diff ever appears, add --substitute-compiler cc to BOTH the
# bless and the check below, consistently.

if [ "$REBLESS" -eq 1 ]; then
    info "reblessing golden: $GOLDEN"
    mkdir -p "$(dirname "$GOLDEN")"
    # normalize writes to stdout (no -o); capture it on the host, then install it
    # atomically so a failed normalize never leaves a truncated golden.
    if ! cdb_compare normalize --sort "/results/${FRESH##*/}" >"$RESULTS_DIR/golden.new.json"; then
        rm -f "$RESULTS_DIR/golden.new.json"
        finish ERROR "cdb-compare normalize failed during rebless"
    fi
    mv "$RESULTS_DIR/golden.new.json" "$GOLDEN"
    info "golden rewritten from this run; review and commit it"
    finish PASS "reblessed golden at $GOLDEN"
fi

if [ ! -f "$GOLDEN" ]; then
    err "no golden at $GOLDEN; produce one with: $0 --rebless $TARGET"
    finish ERROR "missing golden (run --rebless first)"
fi

info "gating fresh CDB against golden"
DIFF_HUMAN="$RESULTS_DIR/golden-diff.txt"
DIFF_JSON="$RESULTS_DIR/golden-diff.json"

# Stage the committed golden into the run dir so the single read-only /results mount
# covers both sides of the comparison (the fresh capture already lives there).
cp "$GOLDEN" "$RESULTS_DIR/golden.json"

set +e
cdb_compare compare /results/golden.json "/results/${FRESH##*/}" >"$DIFF_HUMAN" 2>&1
GOLDEN_RC=$?
set -e
cat "$DIFF_HUMAN" >&2
if [ "$GOLDEN_RC" -eq 0 ]; then
    finish PASS "fresh CDB matches golden (no regression)"
elif [ "$GOLDEN_RC" -ne 1 ]; then
    finish ERROR "cdb-compare did not run (exit $GOLDEN_RC); see $DIFF_HUMAN"
else
    # Save a machine-readable diff alongside the human one for review.
    cdb_compare compare --format json /results/golden.json "/results/${FRESH##*/}" >"$DIFF_JSON" 2>&1 || true
    err "golden mismatch; diffs saved to $DIFF_HUMAN and $DIFF_JSON"
    finish FAIL "fresh CDB differs from golden (regression) - see $DIFF_HUMAN"
fi
