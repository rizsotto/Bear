# Dogfooding harness specification

This is the maintainer's reference for the harness under `tests/dogfooding/`:
the `dogfood-*` contracts it satisfies, the rationale behind each check, and how
to extend it. For running the harness, see `README.md`.

These are contracts on the TEST HARNESS, not on Bear, so they live here and NOT
under `specs/requirements/` (which is reserved for Bear's own contracts).

Scope: non-automated, run by the maintainer at release time. Bear's installed
release binaries are run against a real project inside a throwaway container, and
the captured compilation database is validated. Sources and toolchain live only
in the container, never in the repo or the devcontainer image (the
host-orchestrated Podman model: the orchestrator is POSIX `sh` on the host,
each target runs in a per-project throwaway container).

## How the contracts are organized

- **Run model** -- how a run is built and how outcomes are classified:
  `dogfood-run-containerized`, `dogfood-fixed-paths`, `dogfood-pinned-target`,
  `dogfood-preflight`, `dogfood-build-failure-taxonomy`.
- **Per-target default validation** -- chosen by a `VALIDATION` selector in the
  target's `config.env`: `golden` (zlib) or `oracle` (curl). `none` (ffmpeg,
  kernel) means no default gate; the target is run only with an on-demand check.
- **Check and append** -- `dogfood-check-append`, folded into every default
  run and into `--invariants`, so every target gets it.
- **On-demand checks** -- selected by flag, need no maintained baseline, run
  against any target (`dogfood-parse-sh`: targets with `PARSE_SH_CMD`;
  `dogfood-remap`: targets with `REMAP_FROM`/`REMAP_TO`;
  `dogfood-rewrite-foreign`: oracle targets): `dogfood-determinism`,
  `dogfood-split`, `dogfood-strace`, `dogfood-parse-sh`, `dogfood-remap`,
  `dogfood-rewrite-foreign`, `dogfood-invariants`, `dogfood-replay`,
  `dogfood-clang-consumer`. Each builds+captures once (twice for determinism,
  split, strace and parse-sh) and skips the golden/oracle gate.
- **Fault demonstrations** -- each check must demonstrably catch a fault:
  `dogfood-injected-fault` (`selftest.sh`, in the base image) and the
  in-container consumer fault demo.
- **Metrics** -- `dogfood-metrics-collect`, an additive profiling modifier.
- **Wrapper mechanism** -- `dogfood-wrapper`, a modifier that runs any mode
  with the wrapper mechanism instead of preload.

All comparison, normalization, and gating is done by `cdb-compare` (package
`bear-test-tools`), so the harness needs no `jq`. `run.sh` runs the copy that
ships inside the target image (dogfood-run-containerized), so it needs no host
binary and there is no glibc-mismatch risk from copying the image's dynamically
linked comparator onto an arbitrary host. No evaluation runs on the host:
the host orchestrates (`git archive`, `podman build/run/cp`) and reads the
verdicts (exit codes, rc files, `OUTCOME:` and `summary:` lines) that
container steps wrote. Entry counts are taken in the container too.

Targets never call Bear themselves. `config.env` describes the build;
`capture_cmd` in `internal/lib.sh` spells the capture command line for
every mode. The other Bear calls are `check_append_post` and
`rewrite_foreign_post` in `lib.sh`, and the smoke step and the `--remap`
`--set` in `run.sh`, so a CLI change touches those too.

## dogfood-run-containerized

The suite builds a real project inside a throwaway container using the
installed, release Bear binaries, leaving the repo working tree and the
devcontainer image unmodified. A release/install build is required (not a debug
tree) so `libexec.so` sits at the path the binary resolves via
`INTERCEPT_LIBDIR`; a mismatch makes Bear run but capture nothing, so the
harness verifies interception actually occurred (non-empty capture) before
trusting a run.

Implementation: Bear is built inside the base image from `git archive HEAD`
(committed files only) and installed with `scripts/install.sh` to `PREFIX=/opt/bear`
(default `INTERCEPT_LIBDIR=lib`), giving the layout
`/opt/bear/bin/bear` -> `/opt/bear/libexec/bear/bin/bear-driver` +
`../lib/libexec.so`. The base carries no Rust toolchain (multi-stage build).

The comparator stays in the container model too. The base image also installs
`/opt/bear/bin/cdb-compare`, and every host-side gate (golden, oracle,
determinism, invariants, rebless) runs it there rather than on the host, via the
`cdb_compare` helper in `lib.sh`: it `podman run`s the target image with the run
directory bind-mounted read-only at `/results`, passing `/results/<file>` paths, and the
report/exit code propagate back to the host. So `run.sh` needs no host
`cdb-compare` (removing the copy-out fragility of a dynamically linked binary),
and the comparison is the same version that shipped with the Bear under test.
The golden compare stages the committed golden into the run directory first, so
one read-only mount covers both sides; rebless captures `normalize`'s stdout on
the host and installs it atomically. The in-container `sample` for replay/consumer
already used this image binary.

## dogfood-fixed-paths

The build runs at fixed, well-known container paths so absolute paths in
`directory` (and in arguments) do not vary between runs, making command lines
reproducible and letting the golden check pass with little or no normalization.

Implementation: zlib builds in-tree at the fixed path `/src` (its `./configure`
has no usable out-of-tree mode). The config pins `SRC_DIR=/src`.

## dogfood-pinned-target

A dogfooding configuration is (base image digest, target source revision,
target build type); all are pinned so the golden stays stable. An unpinned base
would let a package update change the compiler under a fixed golden; an unpinned
build type would change the recorded flags. Release is the default build type.

Implementation: `targets/zlib/config.env` pins the fedora:45 base by digest, the
zlib 1.3.1 tarball by URL + sha256, and `BUILD_TYPE=Release`
(`CFLAGS="-O3 -DNDEBUG"`).

## dogfood-preflight

Before launching any container, the suite verifies free disk against a
per-target minimum, that the pinned image digest is present/pullable, and that
the image carries a working Bear (the non-empty-capture check). It exits
non-zero with a clear diagnostic on any failure, so a run never starts only to
leave a torn scratch behind.

Implementation: `run.sh` step 1 checks free disk on the podman graphroot
(`podman info` + `df -Pk`) against `MIN_FREE_KIB` and resolves/pulls the pinned
digest; step 4 runs a trivial `bear -- gcc -c` and asserts the capture is
non-empty before the real build.

## dogfood-build-failure-taxonomy

The harness distinguishes a target build failure (network, source fetch, OOM,
missing target dep, configure/make error) from a Bear/harness failure, and
reports them as distinct outcomes. A target build that fails for its own reasons
is "inconclusive", not a Bear regression.

Implementation: four outcomes with distinct exit codes -
`PASS=0`, `FAIL=1` (golden regression, or oracle matched-TU divergence),
`INCONCLUSIVE=2` (target build failed for its own reasons: target image build,
configure/make), `ERROR=3` (harness or Bear-infra: podman missing, disk/digest
preflight, base or target image build, empty capture, an oracle that matched 0
TUs). `run.sh` prints one final `OUTCOME:` status line.

## dogfood-golden-regression

For the pinned target, the suite compares Bear's output against a tracked golden
using `cdb-compare compare` (order-independent multiset equivalence) and flags
any change. The golden is a frozen, full normalized compilation database emitted
with `cdb-compare normalize --sort`, committed under `tests/dogfooding/goldens/`
(NOT under the git-ignored `results/`). The comparison binary is reused as-is; no
hash-manifest tooling is added. The golden is a change-detector, not an
independent proof of correctness.

Implementation: `goldens/zlib/compile_commands.json` is the frozen golden; the
gate is `cdb-compare compare <golden> <fresh>` run in the target image (via
`cdb_compare`, dogfood-run-containerized), with the golden staged into the run
directory so one read-only mount covers both sides. No normalization flags are
used (same pinned image + fixed `/src` => raw multiset matches); if a benign
compiler-path diff ever appears, add `--substitute-compiler cc` to both the
bless and the check, consistently.

## dogfood-golden-rebless

There is a documented, deliberate procedure to regenerate the golden when a
behavior change is intentional, so re-blessing is explicit and reviewable rather
than automatic.

Implementation: `run.sh --rebless <target>` runs the full pipeline, then instead
of gating runs `cdb-compare normalize --sort <fresh>` in the target image (via
`cdb_compare`), captures its stdout on the host, and installs it atomically at
the golden path, reporting "reblessed" for the maintainer to review and commit.
See README.md for the maintainer-facing procedure.

## dogfood-oracle-cmake

For a CMake-native target, the suite compares Bear's output against the database
CMake itself emits (`CMAKE_EXPORT_COMPILE_COMMANDS=ON`), scoped to the
intersection of translation units. The check passes when matched TUs have
equivalent flags under normalization. Entries present in only one database are
logged as "extras", never failures: CMake lists configured TUs with
configure-time flags, while Bear records the actual make-time command, so a
whole-database equality would be pure noise. The oracle renews itself when the
target updates; no hand-maintained baseline. The oracle target is curl (CMake-
native, small); zlib stays the golden target (autotools).

Implementation: `targets/curl/config.env` sets `VALIDATION=oracle` and pins the
fedora:45 base by digest, curl 8.11.1 by URL + sha256, and `BUILD_TYPE=Release`.
The in-container command (dogfood-fixed-paths) configures out-of-tree (source
`/src`, build `/build`) with `-DCMAKE_EXPORT_COMPILE_COMMANDS=ON` and the
optional dependencies turned off (no TLS/nghttp2/zlib/zstd/brotli/psl/idn/ssh/
ldap), so curl builds with just cmake+gcc+make. The CMake *configure* step is
NOT wrapped by Bear (it is not a compile); only `cmake --build` is, so Bear's
capture lands at `/out/compile_commands.json` and CMake's reference database is
copied to `/out/oracle.json`. Both are pulled out with `podman cp`.

The comparison is done entirely by the image's `cdb-compare` (via `cdb_compare`)
- no allow-list file, no shell JSON surgery:

```sh
cdb-compare compare --intersection --substitute-compiler cc \
    --output-from-o --drop-dependency-flags  <bear.json> <cmake.json>
```

`tests/tools/SPEC.md` documents what each flag does; the reason each is needed
*here* is:

- `--output-from-o` - Bear encodes `output` relative to `directory` and CMake
  relative to the build root, so TUs must match by source plus the absolute
  object path rather than the raw `output` string; it also keeps a source
  compiled into several targets (shared lib, tool) distinct.
- `--drop-dependency-flags` - the make-time compile carries the `-M*` depfile
  flags and CMake's configure-time export omits them (see
  dogfood-divergence-report); they touch only the `.d` side-file.
- `--substitute-compiler cc` - absorbs any compiler-driver path difference
  between the two producers.
- `--intersection` - gates on the `differing` set alone, and its non-vacuity
  clause turns a comparison that matched 0 TUs into a failure rather than a green
  no-op.

Exit 0 = matched TUs equivalent (PASS); exit 1 = a real matched-TU divergence
(FAIL).

## dogfood-divergence-report

The Bear-only and CMake-only "extras" are reported for review, never a failure.
On the pinned build there are 0 Bear-only and ~156 CMake-only extras (CMake
lists every configured TU, including ones a given build target does not actually
compile).

The one known-benign argument difference on matched TUs - the dependency-file
generation flags (`-MD`/`-MMD`/`-MP` and the argument-consuming
`-MF`/`-MT`/`-MQ`/`-MJ`) - is removed by `cdb-compare --drop-dependency-flags`
before the gate. These flags only control the build system's `.d` side-file,
never the object or how a Clang tool parses the TU, so dropping them is a tested,
documented operation of the comparator rather than a hand-maintained shell
allow-list. On the pinned curl build this group is the ENTIRE matched-but-
differing set (221/221 TUs); with it dropped, `differing` is empty and the gate
passes. `run.sh` writes the comparator's full report (its extras lists plus a
`summary:` line) to `results/<target>/<label>/oracle-report.txt`, with a
machine-readable `oracle-compare.json` alongside. There is no rebless for oracle
targets - the oracle is self-renewing, so `--rebless` is rejected for them.

If a future oracle target exhibits a different benign argument difference that
`--drop-dependency-flags` does not cover, extend the comparator with a tested
rule rather than reintroducing a shell allow-list - the comparison logic stays
in one unit-tested place (see "Extending cdb-compare" below).

## dogfood-determinism

The suite can run the same target twice and assert Bear's two outputs are
equivalent under `cdb-compare`. Any difference indicates non-determinism or a
race in Bear itself; the build is its own reference, no golden and no oracle
required. This is target-agnostic: it runs for any target, golden or oracle.

Implementation: `run.sh --determinism <target>` runs the shared preflight, base
+ target image builds, and the non-empty-capture smoke (exactly as a normal
run), then runs the target build TWICE in two distinct fresh throwaway
containers off the same pinned image (`build_and_capture` in `lib.sh`, invoked
once per container - the same body the normal single-run path uses, so the
build-failure taxonomy is identical), and compares the two captures with
`cdb-compare compare <run1> <run2>` (via `cdb_compare`, in the target image). NO
normalization flags are used: the fixed
build paths (`/src`, `/build`) make the two captures multiset-equivalent at the
source, and `cdb-compare` is order-independent, so build parallelism does not
matter. The golden/oracle gate is SKIPPED entirely (determinism is its own
check). `--determinism` with `--rebless` is rejected (ERROR: no golden is
involved); `--inject-fault` outside `--determinism` is likewise an ERROR.

Outcome (reusing the existing taxonomy): both captures equivalent => PASS;
captures differ => FAIL (real Bear non-determinism / a race), with the
`cdb-compare compare` diff saved to `results/<target>/<label>/determinism-diff.txt`
(and `.json`); either build failing for its own reasons => INCONCLUSIVE;
podman/infra/empty-capture => ERROR. Both captures
are written as `compile_commands.run1.json` and `compile_commands.run2.json`.
Determinism is verified on both zlib and curl.

Self-test (the check must demonstrably catch a fault):
`run.sh --determinism --inject-fault <target>` perturbs the SECOND build with an
extra compiler flag so the two builds legitimately diverge, and the check is
shown to FAIL. The fault is injected as a real, different second build, NOT by
editing captured JSON by hand: `run.sh` passes a non-empty `INJECT_CFLAGS` (an
extra `-D...` macro) into the second container only, and each target's
`config.env` threads `${INJECT_CFLAGS:-}` into that build's compiler flags
(`CFLAGS` for zlib's configure, `CMAKE_C_FLAGS` for curl's cmake). On a normal
run and on determinism run 1 the value is empty, a no-op. The FAIL run's
`determinism-diff.txt` shows the injected flag present in run 2's arguments and
absent in run 1's. Both directions are verified for zlib and curl.

Scope boundary: the DROPPED, DUPLICATED, and CORRUPTED-ENTRY faults are NOT
determinism's territory - they belong to `dogfood-invariants`
(dropped/duplicated/empty-arguments) and `dogfood-replay` (corrupted
`directory`), both specified below. Determinism's own fault model is a divergent
second build, which is exactly what `--inject-fault` exercises.

## dogfood-split

Requirement `input-events-format`: recording a build with `bear intercept` and
turning the events into a database with `bear rewrite` gives the same database
as combined mode. `--split` builds the target twice in two fresh containers off
the same image, once in combined mode and once with intercept then rewrite
(`capture_cmd split`), and compares the two captures with no normalization. It
shares the two-run machinery with dogfood-determinism (`two_runs_compare`).

PASS iff equivalent. FAIL = the two paths disagree, or `bear rewrite` exited
non-zero on the events (its exit code is recorded in `/out/verb_rc`, so a
failing Bear verb is told apart from a failing build, which stays
INCONCLUSIVE). Artifact: `split-diff.txt`.

Known limit, from the requirement: a build that deletes a source or response
file after compiling it can make the two differ, since rewrite reads the file
system later. Record such a target here rather than allow-listing it.

## dogfood-strace

Requirement `input-strace-log`: Bear builds the database from the log of
`strace -f`. `--strace` builds the target twice in two fresh containers off the
same image: once in combined mode, once under the man page's strace recipe
(`strace -f -v -s 65535 -y -o /out/build.strace -e
trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork`) followed by
`bear parse strace` on the log, in the same working directory
(`capture_cmd strace`). The two captures are compared with no normalization,
through `two_runs_compare`. strace runs under rootless Podman's default
seccomp profile; no extra capability is needed.

PASS iff equivalent. FAIL = they disagree, or `bear parse strace` exited
non-zero (`/out/verb_rc`). A build that fails under strace is INCONCLUSIVE.
Artifact: `strace-diff.txt`.

If a target shows a real, documented difference (strace cutting a long
environment variable, say), record it here and add a named normalization to
`cdb-compare`; never an allow-list.

## dogfood-parse-sh

Requirement `input-shell-text`: Bear builds the database from a dry run's
shell text. `--parse-sh` (targets that set `PARSE_SH_CMD`, a dry run of their
build: zlib and ffmpeg use `make -nw`) builds once in combined mode and, in a
second fresh container, runs the dry run and reads its output with
`bear parse sh` (`capture_cmd parse-sh`); nothing is compiled there. The two
captures go through `two_runs_compare`.

One named normalization, `--substitute-compiler cc`: parse sh keeps a bare
compiler name as written ("Bare names stay bare", input-shell-text), where
combined mode records the path that was executed. Everything else must match.
PASS iff equivalent; FAIL = they differ, or `bear parse sh` exited non-zero
(`/out/verb_rc`). Artifact: `parse-sh-diff.txt`.

On 2026-12-22: zlib 17 and ffmpeg 1945 entries, equivalent.

## dogfood-remap

The Docker recipe (requirement `output-path-format`, path remapping): build in
one place, use the database in another. `--remap[=N]` (targets that set
`REMAP_FROM` and `REMAP_TO`: zlib, `/src` to `/work`) captures in combined
mode with `--set 'entry.paths.remap=[{from: REMAP_FROM, to: REMAP_TO}]'` (so
`--set` is exercised too). In the same container it then:

1. counts JSON strings in the capture that are `REMAP_FROM` or start with
   `REMAP_FROM/` (`directory`, `file`, `output`, and the source and output in
   the arguments; `grep` in the container); any => FAIL. Flags like
   `-I/src/...` are not remapped by design and not counted;
2. moves the tree from `REMAP_FROM` to `REMAP_TO`, so the old paths are gone;
3. runs the clang-consumer loop (dogfood-clang-consumer) on up to N sampled
   entries (default 20) at the new place. Its verdict maps as in `--consumer`.

Remap does not touch `-I` and similar flags, by design. A target whose flags
hold absolute include paths under `REMAP_FROM` would fail step 3 by design,
so the mode is opt-in per target; zlib's include paths are relative.

On 2026-12-22: zlib, 17 entries, no `/src` left, 17/17 verified at `/work`.

## dogfood-rewrite-foreign

The main CMake use of `bear rewrite` (requirement
`input-compilation-database`): a database another tool wrote goes through
Bear's pipeline. `--rewrite-foreign` (oracle targets only) builds once; in the
same container, while the sources exist, it runs `bear rewrite` on the build
system's own database (`/out/oracle.json`) and `bear check` on it.

Gate: the rewritten database against Bear's capture, on the TU intersection,
with the oracle gate's normalization (`--intersection --output-from-o
--drop-dependency-flags --substitute-compiler cc`); matched=0 is ERROR. Every
TU of Bear's capture must be in the rewritten database: Bear-only above 0 is
FAIL, so a rewrite that drops translation units cannot pass.
`bear rewrite` exiting non-zero is FAIL. `bear check` on the foreign database is
advisory: saved to `rf_check.txt`, its exit code shown in the OUTCOME, never
gated. Artifact: `rewrite-foreign-report.txt`.

On curl (2026-12-22): 221 matched, 0 differing. `bear check` exits 3 with 46
findings, all `dropped by filter.duplicates`: curl compiles those sources into
both the tool and its library, and the default key `[directory, file]` keeps
one entry. That is the documented default, hence advisory.

## dogfood-invariants

For any target, the suite asserts structural invariants on Bear's single
capture: every entry has non-empty `arguments`, every entry has a non-empty
`directory` (a blank `directory` is non-replayable - a `cd ""` consumer lands in
the wrong tree), there are no TRUE duplicates (identical `file` + `output` +
normalized `arguments` - a source compiled into different outputs with different
flags is legitimate, not a duplicate), and the entry count is within a configured
tolerance of the number of object files the build produced. Each invariant is
independently reported. No golden, no oracle, no maintained baseline.

Implementation: `run.sh --invariants <target>` runs the shared preflight, image
builds, and smoke, builds+captures once (`build_and_capture`), then gates on the
exit code of one in-image `cdb-compare invariants --drop-dependency-flags
--expected-objects <N> --tolerance <PCT> --format human <capture>` (via
`cdb_compare`). The whole
structural check - non-empty-arguments, non-empty-directory, no-true-duplicates,
and the entry-count band - lives in the unit-tested comparator (defined in
`tests/tools/SPEC.md`); the harness only supplies `<N>` and `<PCT>` and gates
the exit code (no JSON parsed in shell).
Exit 0 => PASS; exit 1 => FAIL (Bear produced a malformed CDB); a non-1 error or
a build/infra failure maps to ERROR/INCONCLUSIVE via `build_and_capture`. The
human report is saved to `results/<target>/<label>/invariants-report.txt`.

The object count `<N>` is taken IN the container before teardown, by a
per-target `OBJECT_COUNT_CMD` (config.env) written to `/out/object_count` and
pulled out. The instrument is per-target because "objects produced" is not
always "*.o files still on disk":

- curl / ffmpeg leave every object on disk, so the default
  `find $OBJECTS_DIR -name '*.o' | wc -l` is exact;
- zlib's in-tree `make` compiles each library source twice (static + PIC) and
  DELETES the PIC objects at link time (19 survive, 34 produced). Bear's
  default duplicate key `[directory, file]` (since 0c5f95ff, 4.1.5) keeps one
  entry per source, so zlib counts the distinct sources in make's OWN
  dependency graph (`make -Bn`): 17;
- the kernel aggregates objects into built-in.a / linked .o (a `find`
  overcounts) AND a `make -Bn` dry-run does not enumerate its recursive compiles
  (it counts ~0), so it counts Kbuild's per-compile `.foo.o.cmd` files instead.

All are build-system-native, cleanup-independent, Bear-independent. `<PCT>` is
the per-target `OBJECT_TOLERANCE_PCT`.

Graceful degradation: the entry-count cross-check is opt-in and must never block
the always-on structural checks. If `OBJECT_COUNT_CMD` cannot produce a number
(0 / empty), `run.sh` warns and runs `cdb-compare invariants` WITHOUT
`--expected-objects` (entry-count skipped), still gating on non-empty-arguments,
non-empty-directory, and no-true-duplicates. A target whose independent object
count is genuinely hard still gets the structural invariants.

Scale: validated on two larger gate-less (`VALIDATION=none`) targets - ffmpeg
(~1945 TUs, exact: entries == objects == 1945) and the Linux kernel (x86_64
defconfig, ~3000 TUs: Kbuild `.cmd` count 2991 vs entries 3004, a 0.4% match).
The entry-count band is thus a real coverage cross-check at scale (did Bear
capture ~every compile?), not just a small-target nicety; entries == objects
exactly on zlib (17 sources) and curl (221). The kernel run also proves Bear stays
deterministic and its process-tree teardown holds under a high-`-j` build.

## dogfood-replay

The suite takes a sample of Bear's entries and replays each recorded command in
its recorded `directory` with `-fsyntax-only` appended, asserting the compiler
accepts the recorded arguments. A command that fails to replay indicates a
malformed entry (wrong cwd, missing or mangled flag). Sampling size is
configurable. In a throwaway container a generated header may no longer exist,
so a replay failure for a TU that depends on a missing input is *inconclusive*,
not a Bear failure; the sampler preferentially selects TUs whose flags do not
reference build-dir includes to keep replay meaningful.

Implementation: `run.sh --replay[=N] <target>` (default N=20; also `--replay N`)
runs the shared pipeline, builds+captures once, and replays INSIDE the build
container as part of the same `podman run` - the recorded sources and generated
headers exist there only before teardown. The replay loop is one POSIX function
(`replay-loop.sh`) read into the in-container script; the in-image
`/opt/bear/bin/cdb-compare sample <capture> --count N --build-dir <BUILD_DIR>`
selects up to N replayable entries (build-dir-aware ranking is defined in
`tests/tools/SPEC.md`) and emits one shell-quoted replay line per entry
(`directory` then argv). Each is replayed as
`( cd "$dir" && "$@" -fsyntax-only )` and tallied:

- **OK** - the compiler accepted the recorded arguments.
- **INCONCLUSIVE** - the failure stderr matches a missing-file diagnostic ("No
  such file" / "file not found" / "not found") - a build-time input gone after
  teardown.
- **FAIL** - any other failure, including a `directory` that does not exist (a
  corrupted-directory fault, caught before the compile by a `-d` test).

The function writes its tally and any failing commands to `/out/replay_result`
and its return code to `/out/replay_rc`, both pulled out and gated on without
parsing JSON. `BUILD_DIR` comes from config.env (curl `/build`; zlib has no
out-of-tree dir, so its `BUILD_DIR` is `/src`).

Gate (non-vacuity, mirroring the oracle): any real FAIL => FAIL (a malformed
entry); all OK with inconclusive allowed => PASS; EVERY sampled entry
inconclusive (nothing actually verified) => INCONCLUSIVE (replay must not pass
vacuously). On the pinned builds all 20 sampled entries replay OK for both zlib
and curl (0 FAIL, 0 INCONCLUSIVE).

## dogfood-clang-consumer

Feed a sample of the captured database to a REAL clang-tooling consumer over the
recorded entries, IN-container, and assert the tool accepts each. This is the
only check that validates the database WORKS in the tool it exists for -
catching a structurally-valid but semantically-broken DB (a wrong/missing `-I`,
a dropped `-x`, a missing sysroot) that the structural invariants and the replay
check both miss. Same shape as dogfood-replay: reuse `cdb-compare sample`,
categorize OK / FAIL / INCONCLUSIVE, non-vacuous (an all-inconclusive or empty
sample is INCONCLUSIVE, never a vacuous PASS).

Implementation: `run.sh --consumer[=N] <target>` (default N=20; also `--consumer
N`) runs the shared pipeline, builds+captures once, and runs the consumer INSIDE
the build container as part of the same `podman run` - the recorded sources and
generated headers exist there only before teardown, AND the clang tooling lives
in the image (the host has no clang). The consumer loop is one POSIX function
(`consumer-loop.sh`) read into the in-container script, mirroring how
`replay-loop.sh` is wired. It is additive/standalone like `--replay`: mutually
exclusive with the other check modes, allowed on `VALIDATION=none` targets, and
gated on an in-container return code mapped to PASS/FAIL/INCONCLUSIVE/ERROR.

The consumer (chosen empirically, not guessed - the targets build with GCC, so
clang tooling must consume a gcc-built database) is:

```sh
clang-tidy --checks='-*,bugprone-assert-side-effect' --allow-no-checks \
    -p <cdb-dir> <file>
```

clang-tidy reads the gcc-recorded command from the CDB at `-p <cdb-dir>` and
mangles the driver-incompatible flags itself (dropping GCC-only flags clang does
not know) - that cross-compiler consumption is precisely what the check
validates. A single real check forces a full front-end parse (with NO check
enabled clang-tidy short-circuits and never parses, so the gate would be
vacuous); `--allow-no-checks` keeps the run from erroring should that check name
disappear from a future clang-tools. `clangd --check` was rejected as the
consumer: it runs clangd's INTERNAL tweak/refactoring self-tests over the TU and
reports their failures as "N errors" with a non-zero exit even when the AST built
perfectly (every curl TU "built the AST" yet reported up to 60 such bogus
errors), making its exit code useless as a database-validity signal. clang-tidy
with no lint check does a pure parse, so the only `error:` diagnostics are
genuine front-end errors. The consumer also passes `--extra-arg=-Wno-error`: a
recorded `-Werror` (the kernel's `CONFIG_WERROR=y`) would promote clang-only
warnings on a gcc-clean TU to errors, which says nothing about the database.

Categorization (keyed on clang-tidy's `error:` diagnostics):

- **OK** - zero `error:` diagnostics: clang-tidy parsed the TU and built the AST
  from Bear's recorded command. Warnings are expected on a gcc TU under clang and
  are NOT a defect.
- **FAIL** - one or more `error:` diagnostics, INCLUDING a not-found `#include`.
  This relies on the loop's premise: the consumer runs in the LIVE post-build
  container, so every header the build saw (source-tree AND generated) is still
  on disk. A "file not found" therefore is NOT a generated-header-gone artifact
  (that only happens after teardown); it means Bear's recorded include paths do
  not let the tool find a header the build found - the wrong/missing-`-I` defect
  the check exists for.
- **INCONCLUSIVE** - the TU source itself is no longer on disk (the one genuine
  missing-input case, since a TU source, unlike a header, can be a generated
  file). Kept narrow so the not-found-header FAIL signal is not diluted.

Gate (mirroring the oracle / replay non-vacuity): any FAIL => FAIL; all OK
(inconclusive allowed) => PASS; EVERY sampled entry inconclusive (nothing
consumed) => INCONCLUSIVE. The tally and any rejected entries are written to
`results/<target>/<label>/consumer_result`, the return code to `consumer_rc`,
both pulled out and gated on without parsing JSON.

Signal quality on a gcc-built target: meaningful, not noise-dominated. On the
pinned curl build all 20 sampled entries come back OK (`ok=20 fail=0
inconclusive=0`): clang-tidy consumes the gcc-recorded database cleanly, parses
every TU without error, and only the deliberate fault flips a verdict. The
build-dir-aware sampler (`--build-dir <BUILD_DIR>`) avoids generated-header-heavy
TUs, which keeps good entries from tripping the not-found FAIL.

Boundary to scrutinize (the OK<->FAIL line): because a not-found header is FAIL,
a future target whose sampled TUs legitimately depend on a generated header the
build CLEANS before this loop runs would false-FAIL. That does not happen for
curl/zlib (the build leaves its tree intact and the sampler prefers source-tree
TUs); it is the honest trade - keeping not-found as INCONCLUSIVE would have
masked the very wrong-`-I` defect the check is for. If such a target appears,
narrow the FAIL rule to "not-found header NOT reachable from a build-dir
include", rather than blanket-INCONCLUSIVE-ing not-found.

Image requirement: the base image installs `clang clang-tools-extra` in its final
stage (a CONSUMER tool, like `cdb-compare`, NOT a toolchain - so it goes in the
final stage, not the toolchain-only builder), with a `clang-tidy --version` sanity
in the final stage. Every per-target image layers on this base, so the check needs
no per-target change; `BUILD_DIR` from config.env (reused as the sampler's
`--build-dir`) is the only per-target input.

### Consumer fault demonstration

The check must catch a deliberately broken entry: a stripped `-I` the tool then
rejects. Unlike the replay bad-directory fault (a host-side fixture in
`selftest.sh`), this demo MUST run where clang exists - IN the build container -
because the host has no compiler. It is a small, clearly-labeled in-container
one-off, `consumer-fault-demo.sh`, run by the maintainer against the curl target
image:

```sh
podman run --rm --systemd=always \
    -v tests/dogfooding/internal/consumer-loop.sh:/consumer-loop.sh:ro,Z \
    -v tests/dogfooding/internal/consumer-fault-demo.sh:/demo.sh:ro,Z \
    bear-dogfood-curl:<sha> sh /demo.sh
```

It builds curl (so the capture, sources, and headers exist), takes a KNOWN-GOOD
entry the consumer accepts (`altsvc.c` => OK), strips the `-I/src*` flags that
TU needs to find `curl/system.h`, and shows the SAME shipped `consumer_cdb`
function now reports FAIL for that entry. No JSON is hand-edited beyond removing
the one include group; the fault is a real, broken database entry. The demo
exits 0 iff the good entry was OK (rc 0) and the broken entry was caught (rc 1):

```
good: rc=0 (ok=1 fail=0 inconclusive=0)
bad:  rc=1 (ok=0 fail=1 inconclusive=0)
  diag: /src/lib/curl_setup.h:330:10: error: 'curl/system.h' file not found
DEMO PASSED
```

## dogfood-check-append

Bear 5.0 appends to an existing database by default, so the second `make` is
the case every user hits. This test runs in the same container as the capture,
right after it, while the tree is still there, in every default (golden,
oracle) run and in `--invariants`. A rebless skips it.

1. `bear check` on the fresh database must report no findings. Requirement
   `cli-check-database`: a database Bear just wrote, with every source present,
   has none. Since `check` means "would rewrite change this database", this also
   covers rewrite idempotence on a real capture.
2. A no-op rebuild, appending to a copy of the capture, must leave it
   equivalent (`output-append`: nothing is lost on a rerun).
3. Drop the first entry from a copy of the capture (`cdb-compare` must see the
   copy differ, else ERROR), touch that entry's source, rebuild, appending to
   the copy: the entry's `output` must be newer than a marker taken before the
   rebuild (otherwise the step tested nothing and is INCONCLUSIVE, whatever the
   comparison says, since the dropped entry then stays missing), and the copy
   must be equivalent to the capture again. Bear must add the recompiled
   entry back to a database that lacks it (`output-append`); a Bear that
   ignores it FAILs.

Every step works on a copy; the main gate reads the first capture. Outcomes:
check findings or a changed database => FAIL; `bear check` or `cdb-compare`
failing to run, no source to pick, or an entry that cannot be dropped =>
ERROR; a rebuild that fails or does not
rebuild the touched output => INCONCLUSIVE. The run's OUTCOME is the worse of
the gate and this test (FAIL > ERROR > INCONCLUSIVE > PASS); the reason names
both. Artifacts: `check-append-report.txt`, `check-append-build.log`.

The loop lives in `internal/check-append.sh` and never spells Bear's command
line: it calls two hooks, `c1_check` and `c1_rerun`, that `check_append_post` in
`internal/lib.sh` defines from `capture_cmd`. The entry is picked and dropped
with `python3 -I` reading the JSON, so Bear's layout does not matter; nothing
to pick gives ERROR, never a pass. `selftest.sh` fakes the hooks to show the
loop passes a clean database and FAILs on lost entries, on an ignored new
entry and on check findings.

Known limit: a build that deletes a source after compiling it gives check
findings by design (the requirement exempts it). Record such a target here
rather than allow-listing it.

## dogfood-injected-fault

The invariants and replay checks must demonstrably catch injected faults - a
dropped entry, a duplicated entry, an empty/blank field, and a corrupted
`directory`. This is demonstrated by `selftest.sh`, inside the base image, against
tiny, committed, hand-written fault fixtures under `faults/` (so the fault is
unambiguous and not the product of fragile in-shell JSON surgery on a real
capture):

- `faults/duplicate.json` - two byte-identical entries => `cdb-compare
  invariants` FAILS its no-true-duplicates check.
- `faults/empty-arguments.json` - an entry with `"arguments": []` => invariants
  FAILS non-empty-arguments.
- `faults/blank-directory.json` - an entry with `"directory": ""` => invariants
  FAILS non-empty-directory (a `cd ""` consumer lands in the wrong tree, so the
  entry is non-replayable). Distinct from `bad-directory.json`, which holds a
  nonexistent path to exercise REPLAY.
- `faults/undercount.json` - 2 entries asserted against `--expected-objects 3
  --tolerance 0` => invariants FAILS entry-count (the "dropped entry" fault).
- `faults/bad-directory.json` - a valid entry whose `directory` does not exist
  => the replay loop FAILS (the recorded compile can never run from where Bear
  claims it did - the "corrupted directory" fault). `faults/tu/hello.c` is the
  trivial TU it nominally compiles.

`selftest.sh` runs the image's `cdb-compare invariants` against the invariants
fixtures and the SAME `replay-loop.sh` function against the bad-directory
fixture, asserts each check exits non-zero (the fault was caught), adds a
control that an honest CDB passes (no false positive), and prints a clear
pass/fail. It is invoked as `tests/dogfooding/internal/selftest.sh`: on the
host it builds or reuses `bear-dogfood-base:<sha>` (the image `run.sh`
builds), mounts `tests/dogfooding` read-only, and re-runs itself there with
`--in-container`. No target build is needed, so it is fast once the base image
exists.

## dogfood-wrapper

Every run uses the preload mechanism (the Linux default) unless `--wrapper` is
given (requirement `interception-wrapper-mechanism`). `--wrapper` layers on any
mode but `--strace` and `--parse-sh` (they do not build under Bear; `run.sh`
rejects them): after the smoke step, Bear's options get `--set intercept.mode=wrapper`,
and `TARGET_PREPARE_CMD` runs under Bear too (`wrapper_prepare` in
`internal/lib.sh`; its database is thrown away). That is the man page's advice:
a configure step that detects compilers must run under Bear, or it records the
real compiler and the build bypasses the wrappers.

The configure step runs in `sh -c`, so a `cd` or an export in it does not reach
the build, which starts in the image's working directory. That suits curl
(CMake, no `cd`) and zlib (`cd /src` is the working directory anyway), not
openmpi (it exports `PATH` for the build); `run.sh` rejects a configure step
that exports.

The wrappers live in `.bear` under the working directory while Bear runs, so a
configure under Bear records `/src/.bear/cc` and the later build under Bear,
from the same directory, finds it again.

On 2026-12-22: `run.sh --wrapper curl` PASS (oracle 221 matched, 0 differing;
check-append ok). CMake's own database names `/src/.bear/cc`, so the wrappers
were used; Bear's capture names the real compiler and equals the preload
capture. In the suite as `curl default --wrapper`.

## dogfood-metrics-collect

While Bear builds a target, the suite can profile `bear-driver`'s CPU and memory
with rprof (github.com/rizsotto/rprof) and keep the full capture as an artifact.
The profiled subject is `bear-driver` SPECIFICALLY - the component that
accumulates every intercepted execution and serializes the compilation database,
so its memory is the load-bearing scaling signal; the short-lived per-exec
preload and `bear-wrapper` are not profiled.

This is intentionally NOT automated: the harness only COLLECTS the rprof JSONL -
it never parses or summarizes it. The maintainer runs `rprof view` afterward to
render and compare runs.

Implementation: rprof (pinned to its `v1.1.1` release) is baked into the base
image via the existing multi-stage build - compiled in the toolchain-carrying
builder, the ~1 MB static binary copied into the toolchain-free final on PATH.
The `--metrics` flag turns the build into `rprof run -o /out/metrics.jsonl --
bear -- <build>`. Because the `bear` entry script execs `bear-driver` (same PID)
and rprof measures the single launched process WITHOUT following descendants,
this profiles exactly `bear-driver` and excludes the build's compiler processes -
no PID gymnastics needed. The whole JSONL is copied to
`results/<target>/<label>/metrics.jsonl` (determinism's two builds yield
`metrics.run1.jsonl` / `metrics.run2.jsonl`).

`--metrics` is an additive modifier: it layers on any mode (golden / oracle /
determinism / invariants / replay), and on a gate-less (`VALIDATION=none`) target
with no check mode it stands alone as a profiled build whose deliverable is the
artifact. The metrics file is advisory - a missing file warns, never fails - and
the wrapping is runner-controlled (rprof in the base is harmless when unused).

## Adding a new target

A target is a directory under `targets/<name>/` with a `config.env` and whatever
in-container build glue it needs. `config.env` fields (see the existing targets
for working examples):

| Field | Purpose |
|---|---|
| `VALIDATION` | `golden`, `oracle`, or `none`. Omit to default to `golden`. `none` means no default gate; the target runs only with an on-demand check. |
| `BASE_IMAGE` | The base image pinned by digest (dogfood-pinned-target). |
| `<NAME>_VERSION` / `<NAME>_URL` | The source revision, pinned by URL + sha256. |
| `BUILD_TYPE` | Release by default; pins the recorded flags. |
| `SRC_DIR` / `BUILD_DIR` / `OBJECTS_DIR` | Fixed container paths (dogfood-fixed-paths). `BUILD_DIR` is also the sampler's `--build-dir` for replay/consumer. |
| `OBJECT_COUNT_CMD` | Build-system-native object count for the invariants entry-count cross-check. Omit to use the default (`find` for `*.o` under `OBJECTS_DIR`). See dogfood-invariants for why this is per-target. |
| `OBJECT_TOLERANCE_PCT` | Tolerance band for entry-count. |
| `MIN_FREE_KIB` | Preflight free-disk minimum on the podman graphroot. |
| `TARGET_PREPARE_CMD` | Steps before the build, not wrapped by Bear (`cd`, configure, exports). Thread `${INJECT_CFLAGS:-}` into the compiler flags here (or in the build) so `--inject-fault` works (dogfood-determinism). Runs in the same shell as the build, so its `cd` and exports hold. |
| `TARGET_BUILD_CMD` | The build alone, as one command (`make -j"$(nproc)"`, `cmake --build /build`); put any `cd` in `TARGET_PREPARE_CMD`, since the harness prefixes this with `bear ... --` or `strace ...`. Never call `bear` here. |
| `PARSE_SH_CMD` | Optional; a dry run of the build that prints its shell text (`make -nw`), for `--parse-sh`. |
| `REMAP_FROM` / `REMAP_TO` | Optional; enable `--remap`, which moves the tree from one to the other. Only for a target whose flags use relative include paths. |
| `TARGET_FINISH_CMD` | Optional; runs after the build (curl copies CMake's database to `/out/oracle.json`). |
| `BEAR_ARGS` | Optional; Bear's global options for this target (nasm: `--config /opt/bear-config/duplicates.yaml`). The smoke step checks Bear reads the file named by `--config`/`-c`, and that without such an option it reads no file. |

For a golden target, add `goldens/<name>/compile_commands.json` by running
`run.sh --rebless <name>` once and committing the result. For an oracle target,
the build must emit its own reference database and the harness compares against
it -- no committed baseline. A `none` target needs neither; it is exercised only
by `--invariants` / `--determinism` / `--replay` / `--consumer`.

## Extending cdb-compare

Every comparison, normalization, and structural check lives in the
`cdb-compare` binary (package `bear-test-tools`, `crates`/`tests/tools`), not in
shell. That is deliberate: the logic is unit-tested in one place. When a target
surfaces a new benign difference (e.g. an oracle argument mismatch that
`--drop-dependency-flags` does not cover, or a new structural invariant), add a
tested rule to `cdb-compare` and select it with a flag from `run.sh` - do NOT
add a shell allow-list or a `jq` heuristic. See `tests/tools/SPEC.md` for the
comparator's normalization and matching model.
