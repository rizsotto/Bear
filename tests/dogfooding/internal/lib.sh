# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sourced helpers for the dogfooding harness: logging, outcome/exit-code
# constants, preflight checks, and podman wrappers. Keeping these here keeps
# run.sh readable. POSIX sh only; no bashisms.

# --- outcome / exit codes (dogfood-build-failure-taxonomy) -------------------
#
# PASS         = 0  golden regression check passed
# FAIL         = 1  regression: golden mismatch (a real behavioral change)
# INCONCLUSIVE = 2  the target build failed for its own reasons
#                   (configure/make/source-fetch/network/sha/OOM)
# ERROR        = 3  harness or Bear-infra failure (podman missing, disk/digest
#                   preflight, base build, empty capture)
EXIT_PASS=0
EXIT_FAIL=1
EXIT_INCONCLUSIVE=2
EXIT_ERROR=3

# --- logging (everything to stderr; stdout is reserved for data) -------------

log()  { printf '%s\n' "$*" >&2; }
info() { printf '[dogfood] %s\n' "$*" >&2; }
warn() { printf '[dogfood] WARN: %s\n' "$*" >&2; }
err()  { printf '[dogfood] ERROR: %s\n' "$*" >&2; }

# Print the single final status line and exit with the matching code. Takes
# the outcome name and a one-line reason.
finish() {
    _outcome="$1"
    _reason="$2"
    case "$_outcome" in
        PASS)         _code="$EXIT_PASS" ;;
        FAIL)         _code="$EXIT_FAIL" ;;
        INCONCLUSIVE) _code="$EXIT_INCONCLUSIVE" ;;
        ERROR)        _code="$EXIT_ERROR" ;;
        *)            _code="$EXIT_ERROR"; _outcome="ERROR" ;;
    esac
    printf '\n[dogfood] OUTCOME: %s (exit %s) - %s\n' "$_outcome" "$_code" "$_reason" >&2
    exit "$_code"
}

# --- podman wrappers ---------------------------------------------------------

require_podman() {
    if ! command -v podman >/dev/null 2>&1; then
        err "podman not found on PATH"
        finish ERROR "podman is required but not installed"
    fi
}

# Remove a container if it exists; ignore errors (best-effort cleanup).
rm_container() {
    podman rm -f "$1" >/dev/null 2>&1 || true
}

# --- preflight (dogfood-preflight) -------------------------------------------

# (a) Free-disk check on the podman graphroot against a per-target minimum.
preflight_disk() {
    _min_kib="$1"
    _graphroot="$(podman info --format '{{.Store.GraphRoot}}' 2>/dev/null)"
    if [ -z "$_graphroot" ]; then
        err "could not determine podman graphroot"
        return 1
    fi
    # df -Pk: POSIX format, 1024-byte blocks. Field 4 is available blocks.
    _avail_kib="$(df -Pk "$_graphroot" 2>/dev/null | awk 'NR==2 {print $4}')"
    if [ -z "$_avail_kib" ]; then
        err "could not read free disk for graphroot $_graphroot"
        return 1
    fi
    info "graphroot $_graphroot has ${_avail_kib} KiB free (need ${_min_kib} KiB)"
    if [ "$_avail_kib" -lt "$_min_kib" ]; then
        err "insufficient free disk on $_graphroot: ${_avail_kib} KiB < ${_min_kib} KiB"
        return 1
    fi
    return 0
}

# (b) Resolve/verify the pinned base image is present or pullable. Pull by
# digest is idempotent; a failure here means the pin is unreachable.
preflight_image() {
    _image="$1"
    if podman image exists "$_image" 2>/dev/null; then
        info "pinned base image already present: $_image"
        return 0
    fi
    info "pulling pinned base image: $_image"
    if ! podman pull "$_image" >&2; then
        err "could not pull pinned base image: $_image"
        return 1
    fi
    return 0
}

# --- base image (dogfood-run-containerized) ----------------------------------
#
# Build Bear-under-test inside the base image from a 'git archive HEAD'
# context (committed files ONLY; the dirty working tree, uncommitted scratch,
# target/ never reach the image). The caller owns the scratch directory and
# its cleanup trap. A failure here is ERROR (harness / Bear build).
#
#   $1  empty scratch directory for the archive
#   $2  pinned upstream base image (BASE_IMAGE)
#   $3  tag for the built image (bear-dogfood-base:<sha>)
#
# Reads from the caller's environment: REPO_ROOT.
build_base_image() {
    _bbi_dir="$1"
    _bbi_image="$2"
    _bbi_tag="$3"

    info "exporting committed tree (git archive HEAD) to $_bbi_dir"
    (cd "$REPO_ROOT" && git archive HEAD | tar -x -C "$_bbi_dir") || \
        finish ERROR "git archive HEAD failed"

    # 'git archive HEAD' inherently carries only committed files. Assert
    # positively that the harness itself made it in, rather than blocklisting
    # scratch names that could one day be legitimately committed.
    [ -f "$_bbi_dir/tests/dogfooding/run.sh" ] || \
        finish ERROR "git archive is missing tests/dogfooding (commit the harness before building)"

    info "building base image $_bbi_tag"
    if ! podman build \
            --build-arg "BASE_IMAGE=$_bbi_image" \
            -f "$_bbi_dir/tests/dogfooding/base/Containerfile" \
            -t "$_bbi_tag" \
            "$_bbi_dir" >&2; then
        finish ERROR "base image build failed (Bear build or install)"
    fi
}

# --- cdb_compare (dogfood-run-containerized) ----------------------------------
#
# Run the release cdb-compare that ships inside the target image, against files
# in the run directory. The comparison stays in the container model the rest of
# the harness uses: the host needs no cdb-compare binary, and there is no
# glibc-mismatch risk from copying the image's dynamically linked binary out to
# an arbitrary host. RESULTS_DIR is bind-mounted read-only at /results, so callers
# pass in-container paths (`/results/<file>`, e.g. "/results/${FRESH##*/}"). The report
# goes to stdout and the exit code propagates, so the existing `>"$REPORT"`
# redirects and `if cdb_compare ...; then` gates are unchanged from the former
# host-binary calls. All gates run after build_and_capture, so TARGET_TAG (which
# carries /opt/bear/bin/cdb-compare) always exists by the time this is called.
#
# Reads from the caller's environment: TARGET_TAG, RESULTS_DIR.
cdb_compare() {
    podman run --rm \
        -v "$RESULTS_DIR":/results:ro,z \
        "$TARGET_TAG" /opt/bear/bin/cdb-compare "$@"
}

# --- capture command (dogfood-run-containerized) ------------------------------
#
# Spells the capture command line for every mode. Targets describe only their
# build (TARGET_PREPARE_CMD, TARGET_BUILD_CMD, TARGET_FINISH_CMD, BEAR_ARGS in
# config.env); the harness wraps the build here. Other Bear calls live in
# check_append_post, rewrite_foreign_post, run.sh's smoke step and its --remap
# --set, so a CLI change touches those too, not every target.
#
#   $1  capture mode:
#         combined  bear -- BUILD
#         split     bear intercept -- BUILD, then bear rewrite on the events
#                   (dogfood-split). The rewrite's exit code goes to
#                   /out/verb_rc, so a failing Bear verb is told apart from a
#                   failing build.
#         strace    the man page recipe: strace -f records BUILD, then
#                   bear parse strace reads the log (dogfood-strace); exit
#                   code to /out/verb_rc as for split
#         parse-sh  PARSE_SH_CMD (a dry run, e.g. make -nw) prints the build's
#                   shell text, then bear parse sh reads it (dogfood-parse-sh);
#                   nothing is compiled; exit code to /out/verb_rc
#   $2  rprof prefix: empty, or `rprof run -o FILE --` to profile bear-driver
#       (dogfood-metrics-collect; rprof ignores the compiler descendants)
#   $3  output file (default /out/compile_commands.json)
#
# Reads from the caller's environment: TARGET_BUILD_CMD, BEAR_ARGS, PARSE_SH_CMD.
capture_cmd() {
    case "$1" in
        combined)
            printf '%s bear %s --output %s -- %s' \
                "$2" "${BEAR_ARGS:-}" "${3:-/out/compile_commands.json}" "$TARGET_BUILD_CMD" ;;
        split)
            printf '%s bear %s intercept -o /out/events.json -- %s; if bear %s rewrite -i /out/events.json -o %s; then echo 0 > /out/verb_rc; else echo $? > /out/verb_rc; fi' \
                "$2" "${BEAR_ARGS:-}" "$TARGET_BUILD_CMD" "${BEAR_ARGS:-}" "${3:-/out/compile_commands.json}" ;;
        strace)
            printf 'strace -f -v -s 65535 -y -o /out/build.strace -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork %s; if %s bear %s parse strace -i /out/build.strace -o %s; then echo 0 > /out/verb_rc; else echo $? > /out/verb_rc; fi' \
                "$TARGET_BUILD_CMD" "$2" "${BEAR_ARGS:-}" "${3:-/out/compile_commands.json}" ;;
        parse-sh)
            printf '%s > /out/build.sh.txt; if %s bear %s parse sh -i /out/build.sh.txt -o %s; then echo 0 > /out/verb_rc; else echo $? > /out/verb_rc; fi' \
                "$PARSE_SH_CMD" "$2" "${BEAR_ARGS:-}" "${3:-/out/compile_commands.json}" ;;
        *) finish ERROR "unknown capture mode: $1" ;;
    esac
}

# --- wrapper mechanism (dogfood-wrapper) --------------------------------------
#
# Print TARGET_PREPARE_CMD run under Bear, for --wrapper. In wrapper mode a
# configure step that detects compilers must run under Bear too, or it records
# the real compiler and the build bypasses the wrappers (man page, "Empty
# output"). Its database is thrown away. The step runs in `sh -c`, so a `cd` or
# an export in it does not reach the build; the build starts in the image's
# working directory.
#
# Reads from the caller's environment: TARGET_PREPARE_CMD, BEAR_ARGS.
wrapper_prepare() {
    printf "bear %s --output /tmp/bear-prepare.json -- sh -c '%s'" \
        "${BEAR_ARGS:-}" "$TARGET_PREPARE_CMD"
}

# --- check and append (dogfood-check-append) ---------------------------------
#
# Print the in-container post-build snippet that runs check_append
# (internal/check-append.sh) on the fresh capture. The hooks it calls are
# defined here from capture_cmd, so the loop never spells Bear's command line.
# Its verdict lands in /out/c1_result and /out/c1_rc.
#
# Reads from the caller's environment: HERE, BEAR_ARGS, TARGET_BUILD_CMD.
check_append_post() {
    printf 'c1_check() { bear %s check -i "$1"; }\n' "${BEAR_ARGS:-}"
    printf 'c1_rerun() { %s; }\n' "$(capture_cmd combined "" /out/c1-rerun.json)"
    cat "$HERE/internal/check-append.sh"
    printf '\ncheck_append /opt/bear/bin/cdb-compare /out/compile_commands.json /out/c1_result\n'
    printf 'echo $? > /out/c1_rc\n'
}

# --- rewrite a foreign database (dogfood-rewrite-foreign) ---------------------
#
# Print the in-container post-build snippet for an oracle target: run
# `bear rewrite` on the build system's own database (/out/oracle.json) into
# /out/rewrite-foreign.json, its exit code to /out/rf_rc; and `bear check` on
# the same database as an advisory report (/out/rf_check.txt, /out/rf_check_rc).
#
# Reads from the caller's environment: BEAR_ARGS.
rewrite_foreign_post() {
    printf 'if bear %s rewrite -i /out/oracle.json -o /out/rewrite-foreign.json; then echo 0 > /out/rf_rc; else echo $? > /out/rf_rc; fi\n' "${BEAR_ARGS:-}"
    printf 'bear %s check -i /out/oracle.json > /out/rf_check.txt 2>&1\n' "${BEAR_ARGS:-}"
    printf 'echo $? > /out/rf_check_rc\n'
}

# Copy the check-append verdict out of the stopped container and set
# C1_OUTCOME / C1_REASON for finish_gate. A missing verdict is ERROR.
#   $1  container name
#
# Reads from the caller's environment: RESULTS_DIR.
check_append_collect() {
    C1_RESULT="$RESULTS_DIR/check-append-report.txt"
    if ! podman cp "$1:/out/c1_result" "$C1_RESULT" >&2 \
            || ! podman cp "$1:/out/c1_rc" "$RESULTS_DIR/c1_rc" >&2; then
        C1_OUTCOME=ERROR
        C1_REASON="check-append verdict missing from the container"
        return 0
    fi
    podman cp "$1:/out/c1-build.log" "$RESULTS_DIR/check-append-build.log" >/dev/null 2>&1 || true
    cat "$C1_RESULT" >&2
    _c1_tally="$(sed -n 's/^check-append: //p' "$C1_RESULT")"
    case "$(tr -d ' \n\r\t' < "$RESULTS_DIR/c1_rc")" in
        0) C1_OUTCOME=PASS ;;
        1) C1_OUTCOME=FAIL ;;
        2) C1_OUTCOME=INCONCLUSIVE ;;
        *) C1_OUTCOME=ERROR ;;
    esac
    C1_REASON="check-append $C1_OUTCOME (${_c1_tally:-no tally}; see $C1_RESULT)"
    info "$C1_REASON"
}

# finish, folding in the check-append verdict when one was collected: the
# worse outcome wins (FAIL > ERROR > INCONCLUSIVE > PASS) and the reason names
# both parts.
finish_gate() {
    if [ -z "${C1_OUTCOME:-}" ]; then finish "$1" "$2"; fi
    _fg_rank() { case "$1" in FAIL) echo 3 ;; ERROR) echo 2 ;; INCONCLUSIVE) echo 1 ;; *) echo 0 ;; esac; }
    if [ "$(_fg_rank "$C1_OUTCOME")" -gt "$(_fg_rank "$1")" ]; then
        finish "$C1_OUTCOME" "$C1_REASON; gate: $1 - $2"
    fi
    finish "$1" "$2; $C1_REASON"
}

# --- build-and-capture (dogfood-run-containerized + dogfood-fixed-paths) ------
#
# Run the real target build wrapped by Bear in a fresh throwaway container and
# copy the captured compilation database out. Factored out of run.sh STEP 5 so
# the determinism check (dogfood-determinism) can invoke it twice, once per
# fresh container, without duplicating the build-failure taxonomy.
#
# Arguments:
#   $1  container name (must be unique; the caller registers it for cleanup)
#   $2  destination path for the captured compile_commands.json on the host
#   $3  build log path on the host
#   $4  value for INJECT_CFLAGS passed into the container (empty for a normal
#       run; a perturbing flag for the --inject-fault determinism self-test)
#   $5  optional post-build snippet run INSIDE the same container AFTER the
#       build, with `set +e` (so its own failing commands - e.g. replay's
#       deliberate failing compiles - do not abort the script). It runs in the
#       same shell as the build, so it keeps the build's working directory.
#       Used by invariants mode (write /out/object_count) and replay mode (run
#       the replay loop and write /out/replay_result), which both need the
#       container's source/object tree still present before teardown.
#   $6  optional host path for the rprof metrics artifact (dogfood-metrics-
#       collect). When non-empty, the build is profiled with rprof and
#       /out/metrics.jsonl is copied here. Empty => plain bear, no profiling.
#   $7  optional capture mode for capture_cmd (default: combined)
#
# Reads from the caller's environment: TARGET_TAG, TARGET_PREPARE_CMD,
# TARGET_BUILD_CMD, TARGET_FINISH_CMD, BEAR_ARGS.
#
# The entry count is taken INSIDE the container (no evaluation on the host)
# and written to /out/entry_count; it lands next to the capture as
# <capture>.entry_count and in ENTRY_COUNT for the caller.
#
# Outcome taxonomy (calls finish, which exits the whole run):
#   container never started      -> ERROR  (host/cgroup/image infra)
#   build exited non-zero        -> INCONCLUSIVE (target's own configure/make)
#   a Bear verb after the build (rewrite) exited non-zero -> FAIL (Bear's bug)
#   capture missing / empty      -> ERROR  (interception produced nothing)
# On success it returns 0 and leaves the capture at $2.
build_and_capture() {
    _bac_container="$1"
    _bac_dest="$2"
    _bac_log="$3"
    _bac_inject="$4"
    _bac_post="${5:-}"
    _bac_metrics="${6:-}"
    _bac_mode="${7:-combined}"

    if [ -n "$_bac_metrics" ]; then
        _bac_rprof="rprof run -o /out/metrics.jsonl --"
    else
        _bac_rprof=""
    fi
    _bac_capture="$(capture_cmd "$_bac_mode" "$_bac_rprof")"

    info "running real build in container $_bac_container"
    set +e
    podman run --systemd=always --name "$_bac_container" \
        --env "INJECT_CFLAGS=$_bac_inject" \
        "$TARGET_TAG" sh -c "
        set -e
        mkdir -p /out
        $TARGET_PREPARE_CMD
        $_bac_capture
        ${TARGET_FINISH_CMD:-:}
        { grep -c '\"file\"' /out/compile_commands.json || :; } > /out/entry_count
        # Post-build step (invariants/replay) runs without set -e so its own
        # expected failures do not abort the container; it writes result files
        # under /out that the caller pulls out and gates on.
        set +e
        $_bac_post
        :
    " >"$_bac_log" 2>&1
    _bac_rc=$?
    set -e

    if [ "$_bac_rc" -ne 0 ]; then
        # Distinguish a container that never started (host/cgroup/image infra =>
        # ERROR) from one that ran but whose build failed for its own reasons
        # (=> INCONCLUSIVE). If the container does not exist, podman run never
        # launched it.
        if ! podman container exists "$_bac_container" 2>/dev/null; then
            err "podman run never started the container; see $_bac_log"
            finish ERROR "podman run failed to start container (systemd/cgroup/image infra)"
        fi
        err "target build exited $_bac_rc; see $_bac_log"
        finish INCONCLUSIVE "target build failed (configure/make) - log at $_bac_log"
    fi

    # A Bear verb that ran after the build (split mode's rewrite) records its
    # exit code in /out/verb_rc; non-zero is Bear's failure, not the build's.
    _bac_verb_rc_file="${_bac_dest%.json}.verb_rc"
    if podman cp "$_bac_container:/out/verb_rc" "$_bac_verb_rc_file" >/dev/null 2>&1; then
        _bac_verb_rc="$(tr -d ' \n\r\t' < "$_bac_verb_rc_file")"
        if [ "$_bac_verb_rc" != 0 ]; then
            err "the Bear verb after the build exited '$_bac_verb_rc'; see $_bac_log"
            finish FAIL "Bear failed after the build ($_bac_mode mode, exit $_bac_verb_rc) - log at $_bac_log"
        fi
    fi

    # Copy the captured CDB out of the stopped container (sidesteps SELinux relabel).
    if ! podman cp "$_bac_container:/out/compile_commands.json" "$_bac_dest" >&2; then
        finish ERROR "could not copy compile_commands.json out of the container"
    fi
    _bac_count_file="${_bac_dest%.json}.entry_count"
    if ! podman cp "$_bac_container:/out/entry_count" "$_bac_count_file" >&2; then
        finish ERROR "could not copy entry_count out of the container"
    fi
    ENTRY_COUNT="$(tr -d ' \n\r\t' < "$_bac_count_file")"

    # Empty / entry-less capture => ERROR (Bear ran but captured nothing).
    case "$ENTRY_COUNT" in
        ''|*[!0-9]*|0)
            err "captured CDB has no entries: $_bac_dest"
            finish ERROR "empty capture from real build (interception produced nothing)" ;;
    esac
    info "captured CDB: $_bac_dest ($ENTRY_COUNT entries)"

    # Pull the full rprof JSONL out when profiling was enabled. A missing file is
    # a warning, not a failure: the build + capture already succeeded and metrics
    # are an advisory by-product (dogfood-metrics-collect). The file is kept whole
    # for `rprof view` to render/compare later; the harness never parses it.
    if [ -n "$_bac_metrics" ]; then
        if podman cp "$_bac_container:/out/metrics.jsonl" "$_bac_metrics" >&2; then
            info "rprof metrics captured: $_bac_metrics"
        else
            warn "rprof metrics file not found in container (/out/metrics.jsonl)"
        fi
    fi
    return 0
}

# --- oracle validation (dogfood-oracle-cmake, dogfood-divergence-report) ------
#
# The oracle path compares Bear's capture against the database CMake emits, on
# the intersection of translation units. The WHOLE comparison - matching TUs by
# absolute object path (`--output-from-o`), dropping the benign `-M*` depfile
# flags (`--drop-dependency-flags`), bucketing one-sided entries as advisory
# extras and gating on matched-but-differing only (`--intersection`) - is done
# by the image's cdb-compare (via `cdb_compare`, see run.sh STEP 6). No jq and no
# allow-list file: the equivalence logic lives in the unit-tested tests/tools
# crate, not in shell.
