<!-- Diataxis type: how-to -->

# Bear produces an empty compile_commands.json

The most common cause is that the build compiled nothing: an incremental
build with everything already up to date runs no compiler at all, and
Bear only records commands the build actually executes. Rebuild from
clean:

```sh
make clean
bear -- make
```

If a clean rebuild still leaves `[]`, work through the other causes
below, most common first. Each one shows the command that confirms it
and the command that fixes it. If the `[]` came out of `bear parse sh`
instead of a build run under Bear, go to [Capture a complete dry run for
`bear parse sh`](dry-run-capture.md).

Bear ends such a run with a warning that names the reason:

| The warning says | Go to |
|---|---|
| `the build ran no compiler that Bear recognizes` | [The build had nothing to compile](#the-build-had-nothing-to-compile), then the sections after it |
| `no compiler call compiled a source file` | The build only linked, preprocessed or asked for a version. Rebuild from clean |
| `filter rule` | [Source filtering removed everything](#source-filtering-removed-everything) |
| `source file missing` | [`filter.missing_sources`](../../reference/configuration.md#filter) |

## The build had nothing to compile

**Confirm**: check whether the build itself said it did nothing, for
example make's

```
make: Nothing to be done for 'all'.
```

**Fix**: clean first, or build into an empty directory.

## The compiler is not recognized

Bear decides whether a command is a compilation by matching the
executable's filename against a table of known names; a name outside
that table produces no entry, even though the compiler ran and built
your code successfully.

**Confirm**: look for your compiler's name on [Supported
compilers](../../reference/supported-compilers.md), or ask the installed
Bear:

```sh
bear explain --compilers
```

[Diagnostics](#diagnostics) shows which command went unrecognized.

**Fix**: add a `recognize:` hint mapping the executable's path to the
family it behaves like:

```yaml
schema: 5
recognize:
  - match: /usr/local/bin/my-custom-cc
    as: gcc
```

The accepted `as:` values are listed on [Supported
compilers](../../reference/supported-compilers.md#recognize-hints).

## Preload interception is blocked or unavailable

Bear intercepts a build with one of two methods: preload injects a
library into every process the build starts; wrapper puts substitutes for
the known compilers on `PATH`. [Configure
Bear](../../reference/configuration.md#intercept) says which is the
default on your platform and how to force the other. These cases keep
preload from seeing a compilation:

**A statically linked build tool.** It never loads the dynamic linker, so
any compiler it runs directly is invisible to preload.

Confirm with:

```sh
file "$(command -v your-build-tool)"
```

If it says "statically linked", force wrapper mode:

```yaml
schema: 5
intercept:
  mode: wrapper
```

**macOS with System Integrity Protection enabled.** Preload cannot run
there, so wrapper is the default. Forcing preload, there or on Windows,
is a startup error, not an empty database. See [Bear on
macOS](../../platforms/macos.md).

**Running against a container from the outside.** `bear -- docker exec
...` on the host gives an empty database. Bear must run inside the
container: see [Run Bear inside a Docker container](docker.md).

Wrapper mode is the general fallback, but the build has to pick the
wrapper up, covered below.

## The preload library failed to load

If `libexec.so` is missing or broken, the dynamic linker prints a warning
and lets the build run anyway. Only the command Bear launched is
observed, not what it spawns, so a build that runs the compiler through
`make` or a shell script gives an empty database, and Bear still exits `0`
(see [Exit status](../../reference/exit-status.md)).

**Confirm**: look for this line in the build's own standard error, not
Bear's own log output:

```
ERROR: ld.so: object '.../libexec.so' from LD_PRELOAD cannot be preloaded: ignored.
```

**Fix**: see [Troubleshooting](../troubleshooting.md#ld_preload-errors)
for the install-path check.

## Wrapper mode: the build never picks up the wrapper

A step that runs outside Bear can write the real compiler's path into the
build files. Every later call then goes straight to the real compiler. A
`./configure` script or a CMake configure step run outside Bear does
this.

**Confirm**: look for the real compiler's absolute path already baked
into a generated build file (`config.mk`, `CMakeCache.txt`, or similar)
from before the build ran under Bear.

**Fix**: run the configure step under Bear too, then the real build:

```sh
bear --config bear.yml -- ./configure
make clean
bear --config bear.yml --overwrite -- make
```

`--overwrite` discards the configure step's entries. Without it the run
appends, and configure probes whose source still exists stay in the
database.

## The build failed before it reached a compiler

A build that stops before the first compiler call (a dependency that does
not exist, a configure step that aborts) leaves nothing to record. A
compile that fails *after* the compiler started, on a syntax error for
example, still produces an entry.

**Confirm**: check the build's own error output and Bear's exit code
(see [Exit status](../../reference/exit-status.md)); a non-zero exit
with no compiler messages at all points here.

**Fix**: fix whatever stops the build before it reaches a compile step,
then rebuild under Bear.

## Source filtering removed everything

A `filter.sources` rule in the configuration file that is broader than
intended can exclude every compiled file, leaving a `[]` even though the
build compiled normally. The warning then counts them as `filter rule`.
`filter.duplicates` can shorten a database but never empty it (see
[Troubleshooting](../troubleshooting.md#the-output-has-duplicate-entries)).

**Confirm**: temporarily remove the `filter.sources` section from your
configuration and rebuild; if entries appear, a rule there is the cause.

**Fix**: narrow the rule. For example, excluding every `.c` file:

```yaml
schema: 5
filter:
  sources:
    exclude: ["*.c"]
```

produces `[]` for a project with only `.c` sources, by design. See
[Configure Bear](../../reference/configuration.md#filter) for the full
`filter:` syntax.

## Diagnostics

Before anything else, re-run with logging turned on:

```sh
RUST_LOG=info bear -- <build command>
```

Near the end of the output is a summary that tells you which side of
the pipeline lost your entries:

```
Output pipeline:
  semantic events: 5
  current entries: 2
  previous entries: 0 (invalid, dropped: 0)
  filtered entries by duplicate: 0
  filtered entries by source: 0 (source file missing: 0)
  synthesized header entries: 0
  dropped entries (missing working directory): 0
  dropped entries (invalid): 0
  total entries written: 1
```

- `semantic events` near the minimum (as low as 1, just the build
  command itself) means the build never executed a compiler - the
  "nothing to compile" or "build failed early" cases above.
- `semantic events` clearly greater than zero but `current entries: 0`
  means commands ran but none were recognized as a compiler - the
  "compiler not recognized" case.
- `filtered entries by source` or `filtered entries by duplicate`
  greater than zero, with `total entries written` at zero, means
  recognized entries were filtered out by your configuration.

Set `RUST_LOG=debug` instead for more detail: every intercepted command
is tagged `Recognized(...)` or `NotRecognized(...)`, which shows which
command Bear saw and how it classified it.

See also [Troubleshooting](../troubleshooting.md) for a database that is
short or wrong rather than empty, the [Recipes](index.md) index, and the
platform notes for [Linux](../../platforms/linux.md),
[macOS](../../platforms/macos.md), [Windows](../../platforms/windows.md),
and [BSD](../../platforms/bsd.md).
