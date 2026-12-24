# Bear dogfooding harness

Runs pinned real projects in throwaway containers, on a host with Podman.
What it owns, and what other tests own, is in "Kinds of test" in
[`.claude/rules/testing.md`](../../.claude/rules/testing.md).

Do not commit while a suite runs: each run reads HEAD, so the suite would
mix versions. `suite.sh` ends with ERROR and a `head_moved` line if HEAD
moved.

Nothing here touches your repo working tree, your devcontainer, or any cargo
cache: the sources and toolchain live only inside the per-run container.

This file is for running the harness. The design and per-check rationale (why
each check works the way it does, and how to extend one) live in `SPEC.md`.

## Targets and checks

The harness ships seven targets. Each has a default way of validating a capture:

| Target | Build system | Default validation |
|---|---|---|
| `zlib` | autotools | Golden regression (compare against a committed baseline) |
| `curl` | CMake | Oracle (compare against the database CMake itself emits) |
| `pixman` | Meson | Oracle (compare against the database Meson itself emits) |
| `ffmpeg` | custom `configure` | None -- run with an on-demand check below |
| `kernel` | Kbuild | None -- run with an on-demand check below |
| `nasm` | x264, custom `configure` | None -- run with an on-demand check below |
| `openmpi` | OSU benchmarks, autotools | None -- run with an on-demand check below |

On top of the default, every target supports these on-demand checks, each
selected by a flag. They need no baseline, so they run against any target
(`--parse-sh` needs `PARSE_SH_CMD`, so zlib and ffmpeg):

| Flag | Checks that... |
|---|---|
| `--determinism` | two identical builds produce equivalent captures |
| `--split` | `bear intercept` then `bear rewrite` gives the same database as a combined run |
| `--parse-strace` | the build recorded with `strace -f` and read with `bear parse strace` gives the same database as a combined run |
| `--parse-sh` | (zlib, ffmpeg) a dry run read with `bear parse sh` gives the same database as a combined run |
| `--invariants` | the capture is structurally well-formed (no empty/duplicate entries; entry count matches objects built) |

`ffmpeg`, `kernel`, `nasm`, and `openmpi` have no default gate (no golden, no
build-system oracle), so they are run *only* with the on-demand checks; a plain run
against them is rejected with a pointer to those flags. `ffmpeg` and `kernel`
are scale targets. The other two exercise specific toolchains on a real build:

- `nasm` builds x264 (nasm-heavy, mixing nasm and gcc) to confirm Bear records
  a well-formed entry for each nasm assembly compile alongside the C ones. x264
  compiles every bit-depth-dependent source twice (8-bit and 10-bit), so this
  target runs Bear with a config (`targets/nasm/bear.yaml`) that adds
  `arguments` to the duplicate match key, keeping both compiles; the
  `--invariants` entry count then matches the on-disk object count exactly.
- `openmpi` builds the OSU Micro-Benchmarks with the Open MPI `mpicc`/`mpicxx`
  wrappers to confirm, in a real LD_PRELOAD build, that Bear records the wrapper
  command verbatim and collapses the wrapper+gcc-child pair to a single entry
  per translation unit (`--invariants`' no-true-duplicates and entry count).

## Prerequisites

- **Rootless Podman** (developed against podman 5.8.3). The build container runs
  with `--systemd=always`;
  this needs the host's delegated cgroup controllers
  (`/etc/systemd/system/user@.service.d/delegate.conf` with
  `Delegate=cpu cpuset io memory pids`).

- **Free disk** on the podman graphroot (zlib needs ~2 GiB, curl ~4 GiB for the
  images plus the build tree). The harness preflight checks this against each
  target's `MIN_FREE_KIB`.

The first run builds two cached images (`bear-dogfood-base:<sha>` and
`bear-dogfood-<target>:<sha>`, tagged by the Bear commit under test); later runs
reuse them. The base build compiles Bear from `git archive HEAD`, so the first
run takes a few minutes.

## How to run

All commands are run from the repo root.

Before a release, run the suite: one run per area on the cheap targets,
then one table of outcomes. It keeps going past a FAIL and exits 1 if any
run failed, else 3 on any ERROR, else 2 on any INCONCLUSIVE, else 0.

```sh
tests/dogfooding/suite.sh --label rc1          # zlib, curl, pixman, nasm, openmpi
tests/dogfooding/suite.sh --label rc1 --slow   # also ffmpeg and the kernel
```

### Parity with an older release

`compare-labels.sh` reads only this checkout's `results/<target>/<label>/`.
This harness needs Bear 5 (`bear config show`), so it cannot
run a 4.x Bear. Capture the baseline with that release's own harness, from a
worktree of its tag, then copy the capture here.

```sh
git worktree add --detach ../bear-4.3 4.3.1
cp tests/dogfooding/suite.sh ../bear-4.3/tests/dogfooding/   # if it lacks one
(cd ../bear-4.3 && tests/dogfooding/suite.sh --label base43)
mkdir -p tests/dogfooding/results/zlib
cp -r ../bear-4.3/tests/dogfooding/results/zlib/base43-* tests/dogfooding/results/zlib/
tests/dogfooding/suite.sh --label rc1
tests/dogfooding/compare-labels.sh zlib base43-default rc1-default
```

- For one run, use `run.sh --label base43-default zlib` in the worktree.
- Determinism runs: add `--file compile_commands.run1.json`.
- Harnesses older than commit 00535a5c mount results at `/run`. Podman 6.2+
  rejects that, so their gates end in ERROR. The capture is copied out before
  the gates run, so it is still good for parity.
- Labels match `[A-Za-z0-9_-]`, so no dots.
- The compare runs in the image of this checkout's HEAD. Use `--image` to
  pick another.

```sh
# Default validation for a target (golden for zlib, oracle for curl and pixman).
tests/dogfooding/run.sh                 # zlib is the default target
tests/dogfooding/run.sh curl

# On-demand checks (any target; these skip the golden/oracle gate).
tests/dogfooding/run.sh --determinism zlib     # build twice, compare
tests/dogfooding/run.sh --split curl           # intercept + rewrite vs combined
tests/dogfooding/run.sh --parse-strace curl    # strace + parse strace vs combined
tests/dogfooding/run.sh --parse-sh zlib        # make -nw | bear parse sh vs combined
tests/dogfooding/run.sh --invariants curl      # structural well-formedness
tests/dogfooding/run.sh --invariants kernel    # scale target, checks only

# Modifiers.
tests/dogfooding/run.sh --label rc1 curl       # name the run (results/curl/rc1/)
tests/dogfooding/run.sh --keep                 # keep the container for inspection
tests/dogfooding/run.sh --metrics ffmpeg       # also profile bear-driver (see below)
tests/dogfooding/run.sh --wrapper curl         # wrapper mechanism instead of preload

# Prove the checks actually catch faults (fast: runs in the base image,
# no target build). Nothing is evaluated on the host.
tests/dogfooding/internal/selftest.sh
```

Run artifacts land under `results/<target>/<label>/` (git-ignored). Goldens
live under `goldens/<target>/` and are tracked.

Each run also writes `run-info` there: the Bear commit, whether the harness was
dirty, the date, mode, flags and outcome, as `key: value` lines. `suite.sh`
puts the same header (and a final `suite_outcome:` line) in
`results/suite/<label>/summary.txt`. The release skill reads these on a
machine that cannot run Podman, so it can tell which commit a run covered.
See `results/README.md`.

## Outcomes and exit codes

Every run prints one final `OUTCOME:` line and exits with:

| Outcome | Exit | Meaning |
|---|---|---|
| PASS | 0 | The check passed. No regression. |
| FAIL | 1 | The check failed -- a real behavioral change or defect in Bear's output. Read the artifact for that check (below) and either fix Bear or, for the golden, rebless. |
| INCONCLUSIVE | 2 | The target build failed for its own reasons (source fetch, sha, network, configure/make, OOM). Not a Bear regression. |
| ERROR | 3 | Harness or Bear-infrastructure failure: podman missing, disk/digest preflight, base or target image build, an empty capture (a `libexec` / `INTERCEPT_LIBDIR` mismatch), or an oracle that matched 0 units. |

## Understanding a FAIL

Each check writes a human-readable artifact under `results/<target>/<label>/`.
On a FAIL, start there:

| Check | What a FAIL means | Read |
|---|---|---|
| Golden | The capture drifted from the committed baseline. | `git diff` on the golden; if the change is intentional, rebless (below) |
| Oracle | Matched units diverge from the build system's own database. | the `matched but differing` section of `oracle-report.txt` |
| Determinism | Two identical builds produced different captures -- real non-determinism or a race in Bear. | `determinism-diff.txt` |
| Split | intercept + rewrite gave a different database than combined mode, or `bear rewrite` failed. | `split-diff.txt` (rewrite output in `build.run2.log`) |
| Parse-strace | strace + `bear parse strace` gave a different database than combined mode, or the parse failed. | `parse-strace-diff.txt` (parse output in `build.run2.log`) |
| Parse-sh | a dry run + `bear parse sh` gave a different database than combined mode (beyond the bare compiler name), or the parse failed. | `parse-sh-diff.txt` (parse output in `build.run2.log`) |
| Invariants | Bear produced a malformed database (empty/duplicate entry, or the entry count is off from objects built). | `invariants-report.txt` |

## Reblessing the golden

The golden is a frozen, normalized capture -- a change-detector, not a proof of
correctness. When a behavior change is *intentional* (Bear deliberately changed
the flags it records, or the pinned zlib/base moved), regenerate it on purpose:

```sh
tests/dogfooding/run.sh --rebless zlib
```

This runs the full pipeline and then, instead of gating, overwrites
`goldens/zlib/compile_commands.json` with the fresh normalized capture and
reports "reblessed" (exit 0). The new golden is left in the working tree for you
to:

1. Inspect the diff (`git diff tests/dogfooding/goldens/zlib/`) and confirm the
   change is the one you intended.
2. Commit it with a message explaining *why* the recorded behavior changed.

Reblessing is never automatic -- a normal run only ever reads the golden and
fails on mismatch, so an unintended change cannot silently overwrite it. Oracle
targets (curl, pixman) have no golden and reject `--rebless`; the build system's reference renews
itself when the target updates.

## Metrics: profiling bear-driver

`--metrics` additionally profiles `bear-driver`'s CPU and memory with
[rprof](https://github.com/rizsotto/rprof) while it builds the target, and keeps
the full JSONL at `results/<target>/<label>/metrics.jsonl` (determinism yields
`metrics.run1.jsonl` / `metrics.run2.jsonl`). It layers on any run:

```sh
tests/dogfooding/run.sh --metrics ffmpeg               # profiled build, metrics only
tests/dogfooding/run.sh --metrics --invariants curl    # invariants plus a profile
tests/dogfooding/run.sh --metrics --determinism zlib   # two builds, two profiles
```

The harness only *collects* the file; render and compare runs yourself with
`rprof view`. It is harmless when `--metrics` is not given.

## Turn a real build into an integration fixture

1. `tests/dogfooding/run.sh --split --label L TARGET` keeps the real build's
   events as `results/TARGET/L/compile_commands.run2.events.json`.
2. `tests/dogfooding/sample-fixture.sh TARGET L [N]` picks N compiler events
   (default 5, spread over the build; the rule is in the script header) and
   writes `results/TARGET/L/fixture/events.json` plus `expected.json`, the
   output of `bear rewrite --no-local-lookups` on them. It runs in the base
   image; nothing is read on the host.
   The image is the current HEAD's base image, not necessarily the Bear that
   made the events. `expected.json` is a golden from the Bear under test: it
   freezes today's behavior and catches regressions only. The script blanks
   each event's environment (so env-derived flags such as CPATH drop out; the
   pair stays consistent), reads Bear-made events only, and checks
   `expected.json` against the run's real capture with `cdb-compare compare
   --intersection`.
3. Review both files. Only compile calls with `-c` are picked, so link steps
   are skipped.
4. Copy the reviewed pair into `tests/integration/tests/fixtures/data/`
   (next to `zlib.make-n.sh`), named after the target, and add a test in
   `tests/integration/tests/cases/rewrite.rs` that reads `events.json` with
   `include_str!`, runs `bear rewrite --no-local-lookups` and compares with
   `expected.json`. Tag it `// Requirements: input-events-format`.

Licensing: command-line excerpts from zlib, curl and pixman are likely fine.
Check the licence before you commit excerpts from the kernel or ffmpeg.

## What the harness does NOT do

- It does not modify the repo working tree, the devcontainer image, or any cargo
  cache. Sources and toolchain live only in the throwaway container.
- It does not leave its per-run container behind (unless `--keep`). It does keep
  the two cached images so reruns are fast; remove them when done with
  `podman rmi bear-dogfood-<target>:<sha> bear-dogfood-base:<sha>`.
- It does not parse or summarize the metrics profile -- that is `rprof view`'s
  job.
