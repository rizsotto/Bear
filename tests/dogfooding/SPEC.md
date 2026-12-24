# Dogfooding harness specification

The `dogfood-*` contracts on the harness under `tests/dogfooding/`: what each
check does, its gate, and its known limits. For running the harness, the flags
and the outcome table, see `README.md`.

These are contracts on the TEST HARNESS, not on Bear, so they live here and NOT
under `specs/requirements/`.

Scope: what the dogfooding test owns, and what other tests own, is in "Kinds
of test" in [`.claude/rules/testing.md`](../../.claude/rules/testing.md). It
runs the installed release binaries inside a throwaway container. The suite
must not span a commit: `suite.sh` reports ERROR and `head_moved` if HEAD
changed. Sources and toolchain live only
in the container, never in the repo or the devcontainer image. The orchestrator
is POSIX `sh` on the host; each target runs in a per-project container.

## How the contracts are organized

- **Run model**: `dogfood-run-containerized`, `dogfood-fixed-paths`,
  `dogfood-pinned-target`, `dogfood-preflight`, `dogfood-build-failure-taxonomy`.
- **Default validation**, chosen by `VALIDATION` in `config.env`: `golden`
  (zlib) or `oracle` (curl, pixman). `none` (ffmpeg, kernel, nasm, openmpi) means no
  default gate; the target runs only with an on-demand check.
- **On-demand checks**, selected by a flag, no maintained baseline:
  `dogfood-determinism`, `dogfood-split`, `dogfood-parse-strace`,
  `dogfood-parse-sh`, `dogfood-invariants`. They are mutually exclusive, and each skips the
  golden/oracle gate. Determinism, split, parse-strace and parse-sh build twice.
- **Fault demonstration**: `dogfood-injected-fault` (`selftest.sh`).
- **Modifiers**: `dogfood-metrics-collect`, `dogfood-wrapper`.
- **Tools**: `dogfood-suite`, `dogfood-compare-labels`.

All comparison, normalization and gating is done by `cdb-compare` (package
`bear-test-tools`), so the harness needs no `jq`. Targets never call Bear
themselves: `config.env` describes the build, and `capture_cmd` in
`internal/lib.sh` spells the capture command line for every mode. The other Bear
call is the smoke step in `run.sh`, so a CLI change touches that too.

## dogfood-run-containerized

The suite builds a real project in a throwaway container with the installed
release Bear, leaving the working tree and the devcontainer image unmodified. A
release/install build is required so `libexec.so` sits where the binary resolves
it (`INTERCEPT_LIBDIR`); a mismatch runs but captures nothing, so the harness
checks that interception happened (non-empty capture) before trusting a run.

Bear is built in the base image from `git archive HEAD` (committed files only)
and installed with `scripts/install.sh` to `PREFIX=/opt/bear`. The base carries
no Rust toolchain (multi-stage build). It also installs `/opt/bear/bin/cdb-compare`.

No evaluation runs on the host. Every gate runs `cdb-compare` through the
`cdb_compare` helper in `lib.sh`: `podman run` of the target image with the run
directory mounted read-only at `/results`. The comparator is then the version
shipped with the Bear under test, with no glibc mismatch. The host reads only
verdicts (exit codes, rc files, `OUTCOME:` and `summary:` lines). The golden is
staged into the run directory first, so one mount covers both sides.

## dogfood-fixed-paths

The build runs at fixed container paths (zlib in-tree at `/src`; curl and pixman
source `/src`, build `/build`), so absolute paths in `directory` and arguments do not
vary and the raw multiset matches.

## dogfood-pinned-target

A configuration is (base image digest, target source revision, build type), all
pinned, so goldens stay stable. `config.env` pins the base by digest, the source
by URL + sha256, and `BUILD_TYPE=Release`.

## dogfood-preflight

Before any container, the suite checks free disk on the podman graphroot against
`MIN_FREE_KIB`, that the pinned digest is present or pullable, and (smoke step)
that `bear -- gcc -c` gives a non-empty capture. The smoke step also checks that
Bear reads the intended configuration: the file named by `--config`/`-c` in
`BEAR_ARGS`, and no file when there is no such option. Any failure is ERROR.

## dogfood-build-failure-taxonomy

A target build that fails for its own reasons is not a Bear regression.
`run.sh` prints one final `OUTCOME:` line:

- `PASS=0`
- `FAIL=1`: golden regression, oracle matched-TU divergence, or a failed check
- `INCONCLUSIVE=2`: the target build failed (image build, configure, make)
- `ERROR=3`: harness or infra failure (podman missing, preflight, base image,
  empty capture, an oracle that matched 0 TUs, a comparator that did not run)

## dogfood-golden-regression

For a golden target, Bear's output is compared with a tracked golden by
`cdb-compare compare <golden> <fresh>` (order-independent multiset
equivalence). The golden is a full database written by
`cdb-compare normalize --sort`, committed under `goldens/<target>/`. It is a
change detector, not proof of correctness. No normalization flags are used. If a
benign compiler-path diff appears, add `--substitute-compiler cc` to both the
bless and the check.

## dogfood-golden-rebless

`run.sh --rebless <target>` runs the pipeline, then instead of gating writes
`cdb-compare normalize --sort <fresh>` atomically to the golden path, for the
maintainer to review and commit. It is rejected for oracle targets and with any
on-demand check.

## dogfood-oracle-cmake

For an oracle target (curl with CMake, pixman with Meson), Bear's output is
compared with the database the build system itself emits (CMake with
`CMAKE_EXPORT_COMPILE_COMMANDS=ON`, Meson natively), over the intersection of
TUs. Entries in only one database are reported as extras, never failures: the
build system lists configured TUs with configure-time flags, Bear records the
actual command. The oracle renews itself; there is no baseline.

Only the build step runs under Bear (`cmake --build`, `ninja`); the configure
step does not. Bear's capture is `/out/compile_commands.json`, the build
system's is copied to `/out/oracle.json` by `TARGET_FINISH_CMD`. The gate:

```sh
cdb-compare compare --intersection --substitute-compiler cc \
    --output-from-o --drop-dependency-flags  <bear.json> <oracle.json>
```

Flag semantics are in `tests/tools/SPEC.md`. Why each is needed here:

- `--output-from-o`: needed for CMake. Bear writes `output` relative to
  `directory`, CMake relative to the build root, so TUs match by source plus
  absolute object path. It also keeps a source built into several targets
  distinct.
- `--drop-dependency-flags`: needed for CMake. The make-time compile has the
  `-M*` depfile flags, CMake's export does not. They only affect the `.d`
  side-file. Meson's export carries `-MD -MQ -MF`, so for pixman this is a
  no-op.
- `--substitute-compiler cc`: absorbs compiler-driver path differences.
- `--intersection`: gates on `differing` alone; its non-vacuity clause turns a
  0-TU match into a failure.

Exit 0 is PASS, 1 is FAIL. `run.sh` writes the full report to
`oracle-report.txt` and `oracle-compare.json` under `results/<target>/<label>/`.

pixman is pure C with no required dependencies; Meson, Ninja and gcc build it
in about a minute. It compiles per-ISA SIMD variants of one library with
different flags, so it exercises per-file flag handling. It passes the gate
with no extra normalization.

## dogfood-divergence-report

Bear-only and oracle-only extras are reported for review, never a failure. The
known benign difference on matched TUs is the dependency-file flags, removed by
`--drop-dependency-flags`. If another benign difference appears, extend the
comparator with a tested rule (see "Extending cdb-compare"), never a shell
allow-list.

## dogfood-determinism

Run the target twice in two fresh containers off the same image and compare the
two captures with `cdb-compare compare` (no normalization: fixed paths make
them equal, and the compare is order-independent). A difference means Bear is
non-deterministic or racy. Any target, golden or oracle.

PASS if equal. FAIL if they differ (diff in `determinism-diff.txt` and `.json`).
A build failure is INCONCLUSIVE; infra or empty capture is ERROR. Captures are
`compile_commands.run1.json` and `compile_commands.run2.json`. `--determinism`
with `--rebless` is ERROR.

`--inject-fault` (only with `--determinism`, else ERROR) shows the check can
fail. It gives the SECOND container a non-empty `INJECT_CFLAGS` (an extra `-D...`
macro) that each target's `config.env` threads into its compiler flags
(`${INJECT_CFLAGS:-}`). It is a real, different build, not hand-edited JSON.
Dropped, duplicated and corrupted entries are not determinism's job; they belong
to `dogfood-invariants`.

## dogfood-split

Requirement `input-events-format`: `bear intercept` then `bear rewrite` gives
the same database as combined mode. `--split` builds the target in two fresh
containers, combined and intercept-then-rewrite (`capture_cmd split`), and
compares with no normalization (`two_runs_compare`, shared with determinism).

PASS if equal. FAIL if they differ or `bear rewrite` exits non-zero
(`/out/verb_rc`, which tells a failing verb from a failing build, which stays
INCONCLUSIVE). Artifact: `split-diff.txt`.

It also keeps the second container's events as `compile_commands.run2.events.json` in the results
directory (a real build's events). `sample-fixture.sh` samples them into an
integration fixture candidate.

Known limit: a build that deletes a source or response file after compiling it
can make the two differ, since rewrite reads the file system later. Record such
a target here rather than allow-list it.

## dogfood-parse-strace

Requirement `input-strace-log`: `--parse-strace` builds once in combined mode
and once under the man page's recipe (`strace -f -v -s 65535 -y -o
/out/build.strace -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork`)
followed by `bear parse strace` on the log in the same working directory
(`capture_cmd parse-strace`). Compared with no normalization. strace needs no
extra capability under rootless Podman.

PASS if equal. FAIL if they differ or `bear parse strace` exits non-zero. A
build that fails under strace is INCONCLUSIVE. Artifact: `parse-strace-diff.txt`.
A real, documented difference gets a named normalization in `cdb-compare`, never
an allow-list.

## dogfood-parse-sh

Requirement `input-shell-text`: `--parse-sh` needs `PARSE_SH_CMD` in `config.env`
(a dry run of the build: zlib and ffmpeg use `make -nw`). It builds once in
combined mode, and in a second container runs the dry run and reads it with
`bear parse sh` (`capture_cmd parse-sh`); nothing is compiled there.

One normalization, `--substitute-compiler cc`: parse sh keeps a bare compiler
name as written, combined mode records the executed path. PASS if equal. FAIL if
they differ or `bear parse sh` exits non-zero. Artifact: `parse-sh-diff.txt`.

## dogfood-invariants

Structural checks on one capture, with no golden or oracle: every entry has
non-empty `arguments` and non-empty `directory`; there are no TRUE duplicates
(same `file` + `output` + normalized `arguments`; one source built into
different outputs is legitimate); and the entry count is within a tolerance of
the number of objects the build produced. Each is reported separately.

`--invariants` builds once, then gates on the exit code of one in-image
`cdb-compare invariants --drop-dependency-flags --expected-objects <N>
--tolerance <PCT> --format human <capture>`. The checks live in the unit-tested
comparator (`tests/tools/SPEC.md`); the harness only supplies `<N>` and `<PCT>`.
Exit 0 is PASS, 1 is FAIL (malformed database). The report is
`invariants-report.txt`.

`<N>` is counted in the container before teardown by the per-target
`OBJECT_COUNT_CMD` (written to `/out/object_count`), and `<PCT>` is
`OBJECT_TOLERANCE_PCT`. The count must be build-system-native and independent of
Bear and of cleanup. The default is `find $OBJECTS_DIR -name '*.o' | wc -l`
(exact for curl, ffmpeg). Overrides:

- zlib compiles each library source twice (static and PIC) and deletes the PIC
  objects. Bear's default duplicate key `[directory, file]` keeps one entry per
  source, so zlib counts the distinct sources in `make -Bn`.
- the kernel aggregates objects (a `find` overcounts) and `make -Bn` does not
  expand its recursive compiles, so it counts Kbuild's `.foo.o.cmd` files.

Graceful degradation: the entry-count check is opt-in and never blocks the
others. If `OBJECT_COUNT_CMD` yields 0 or empty, `run.sh` warns and runs without
`--expected-objects`.

## dogfood-injected-fault

The checks must demonstrably catch faults. `internal/selftest.sh` does this in
the base image, against small committed fixtures under `faults/`. On the host it
builds or reuses `bear-dogfood-base:<sha>`, mounts `tests/dogfooding` read-only,
and re-runs itself with `--in-container`. It needs no target build.

- `faults/duplicate.json`: two identical entries; `cdb-compare invariants` must
  fail no-true-duplicates.
- `faults/empty-arguments.json`: `"arguments": []`; must fail non-empty-arguments.
- `faults/blank-directory.json`: `"directory": ""`; must fail non-empty-directory.
- `faults/undercount.json`: 2 entries against `--expected-objects 3 --tolerance
  0`; must fail entry-count (the dropped-entry fault).

Each fault must exit non-zero. A control honest database must pass (no false
positive).
Exit 0 means every fault was caught; 1 means one was missed.

## dogfood-wrapper

Every run uses the preload mechanism unless `--wrapper` is given (requirement
`interception-wrapper-mechanism`). `--wrapper` layers on any mode except
`--parse-strace` and `--parse-sh`, which do not build under Bear (rejected).
After the smoke step, Bear's options get `--set intercept.mode=wrapper`, and
`TARGET_PREPARE_CMD` also runs under Bear (`wrapper_prepare` in `lib.sh`; its
database is discarded). A configure step that detects compilers must run under
Bear, or it records the real compiler and the build bypasses the wrappers.

The configure step runs in `sh -c`, so a `cd` or export in it does not reach the
build. That suits curl and zlib, not a target that exports `PATH`; `run.sh`
rejects a prepare command that exports. The wrappers live in `.bear` under the
working directory, so configure and build under Bear, from the same directory,
find the same wrappers. In the suite this is `curl default --wrapper`.

## dogfood-metrics-collect

`--metrics` profiles `bear-driver` (the component that accumulates every
execution and writes the database; its memory is the scaling signal) with rprof
(pinned to `v1.1.1`, baked into the base image). The build becomes `rprof run -o
/out/metrics.jsonl -- bear -- <build>`. The `bear` entry script execs
`bear-driver` and rprof does not follow descendants, so only `bear-driver` is
measured. The harness only collects `results/<target>/<label>/metrics.jsonl`
(`metrics.run1.jsonl` and `metrics.run2.jsonl` for determinism); it never
parses it. The maintainer runs `rprof view`.

It layers on any mode, and on a `VALIDATION=none` target with no check it stands
alone as a profiled build. A missing file warns, never fails.

## dogfood-suite

`suite.sh [--label L] [--slow] [--metrics]` is the release run: the self-test,
then the `RUNS` list (one `TARGET MODE [FLAGS...]` per line), and with `--slow`
the `SLOW_RUNS` list (ffmpeg, kernel). It keeps going past failures and prints
one table. Exit: 1 if any run FAILed, else 3 if any ERROR, else 2 if any
INCONCLUSIVE, else 0. A new check gets a line in `RUNS`.

Run records: every `run.sh` run writes `results/<target>/<label>/run-info`
when it finishes, with any outcome, as `key: value` lines: `bear_commit`,
`harness_dirty`, `date` (UTC), `target`, `label`, `mode`, `flags`, `outcome`,
`reason`. The file is removed when a run starts, so a run killed early leaves
none, and so does an early ERROR before the run starts. Bear and `cdb-compare`
are built from `git archive HEAD`, so the binary always equals `bear_commit`;
only the harness is read from the working tree, and `harness_dirty` is `yes`
when `tests/dogfooding` differs from HEAD (untracked files count).
`summary.txt` starts with `bear_commit`, `harness_dirty`, `date`, `label` and
`slow`, then the table, and ends with `suite_outcome:` (the worst outcome,
in the order of the exit code). Release steps read these files; they never
run the harness.

## dogfood-compare-labels

`compare-labels.sh [--image IMG] [--file NAME] TARGET LABEL_A LABEL_B [--
FLAGS...]` compares the captures of two labeled runs of one target (for example
a baseline Bear release against the candidate) with the in-image `cdb-compare`.
Extra flags after `--` go to `cdb-compare compare`. Exit 0 equal, 1 different,
3 harness error.

## Adding a new target

A target is a directory `targets/<name>/` with a `config.env`, a `Containerfile`
and any in-container build glue. `config.env` fields:

| Field | Purpose |
|---|---|
| `VALIDATION` | `golden`, `oracle`, or `none`. Default `golden`. |
| `BASE_IMAGE` | Base image pinned by digest (dogfood-pinned-target). |
| `<NAME>_VERSION` / `<NAME>_URL` / `<NAME>_SHA256` | Source revision, pinned by URL + sha256. `run.sh` passes every `<NAME>_URL` and `<NAME>_SHA256` from `config.env` as build-args. |
| `BUILD_TYPE` | Release by default; pins the recorded flags. |
| `SRC_DIR` / `OBJECTS_DIR` | Fixed container paths (dogfood-fixed-paths). |
| `OBJECT_COUNT_CMD` | Object count for the invariants entry-count check. Omit for the `find` default (dogfood-invariants). |
| `OBJECT_TOLERANCE_PCT` | Tolerance band for entry-count. |
| `MIN_FREE_KIB` | Preflight free-disk minimum. |
| `TARGET_PREPARE_CMD` | Steps before the build, not wrapped by Bear (`cd`, configure, exports). Thread `${INJECT_CFLAGS:-}` into the compiler flags so `--inject-fault` works. Same shell as the build, so `cd` and exports hold (except with `--wrapper`, see dogfood-wrapper). |
| `TARGET_BUILD_CMD` | The build alone, one command; put any `cd` in `TARGET_PREPARE_CMD`. The harness prefixes it with `bear ... --` or `strace ...`. Never call `bear` here. |
| `PARSE_SH_CMD` | Optional; a dry run printing the build's shell text (`make -nw`), for `--parse-sh`. |
| `TARGET_FINISH_CMD` | Optional; runs after the build (curl and pixman copy the build system's database to `/out/oracle.json`). |
| `BEAR_ARGS` | Optional; Bear's global options (nasm: `--config /opt/bear-config/duplicates.yaml`). |

For a golden target, run `run.sh --rebless <name>` once and commit
`goldens/<name>/compile_commands.json`. For an oracle target, the build must emit
its own reference database; no committed baseline. A `none` target needs neither.
Add a `RUNS` line in `suite.sh` for the checks the target should join.

## Extending cdb-compare

Every comparison, normalization and structural check lives in `cdb-compare`
(package `bear-test-tools`, `tests/tools`), not in shell, so the logic is
unit-tested in one place. When a target shows a new benign difference or needs a
new structural invariant, add a tested rule to `cdb-compare` and select it with
a flag from `run.sh`. Do NOT add a shell allow-list or a `jq` heuristic. The
normalization and matching model is in `tests/tools/SPEC.md`.
