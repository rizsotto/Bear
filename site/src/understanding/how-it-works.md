<!-- Diataxis type: explanation -->

# How Bear works

Bear does two separate things: it captures which commands a build runs,
and it recognizes which of them are compilations worth recording. The
first step produces a stream of execution events (program, arguments,
working directory, environment). The second turns the compiler calls
among them into compilation database entries.

`bear -- <build>` does both in one process. `bear intercept` and
`bear rewrite` run them as two steps, with a file of events in between.
`bear parse sh` rebuilds the events from text and runs nothing. For the
commands themselves see [Getting started with
Bear](../tutorials/getting-started.md) and the
[Recipes](../guides/recipes/index.md).

## Two ways to capture a real build

Interception observes the build as it runs. Bear has two mechanisms for
it and uses one per run, chosen before the build starts. The platform
pages ([Linux](../platforms/linux.md), [macOS](../platforms/macos.md),
[Windows](../platforms/windows.md), [BSD](../platforms/bsd.md)) name the
default, and [Configure Bear](../reference/configuration.md) explains how
to force the other one.

**Preload** injects a small shared library into every process the build
starts (`LD_PRELOAD` on Linux and the BSDs, `DYLD_INSERT_LIBRARIES` on
macOS). The library intercepts the `exec` family of calls, as well as
`posix_spawn`, `popen` and `system`. It reports each call and lets it
proceed unchanged. So it sees every compiler call, however the build
found the compiler.

It has two limits. It cannot see into a statically linked executable,
because that never loads the dynamic linker. It cannot run on Windows,
which has no preloading facility, or on macOS with System Integrity
Protection enabled, which strips `DYLD_INSERT_LIBRARIES` from protected
executables.

**Wrapper** puts a reporting executable where the compiler is expected to
be. Bear creates a `.bear/` directory with one wrapper for each compiler
it recognizes on `PATH`. It puts that directory first on `PATH` and
points variables such as `CC` and `CXX` at it. The wrapper reports the
call, then runs the real compiler by its absolute path.

This works on every platform, but only for compilers the build reaches
through `PATH` or such a variable. A step that looks up the compiler on
its own, such as `./configure`, has to run under Bear too.

Neither mechanism is a fallback for the other. Forcing preload where it
is unavailable is a startup error that names wrapper mode, and the build
does not run.

## From an intercepted call to the driver

Both mechanisms report the same way. `bear-driver`, the process that runs
the build, opens a UNIX domain socket in a private directory. Each
preload library or wrapper connects to it and writes one event per
execution. On Windows the driver listens on the loopback interface
instead. It does the same when no directory for the socket is usable. The
[configuration reference](../reference/configuration.md#intercept) says
where the socket goes and who may connect.

## Reconstructing events without running anything

`bear parse sh` skips capture. It reads shell command text, such as a
build system's dry run (`make -n`) or a saved build log, and rebuilds the
executions that the text describes. It understands a documented subset of
`sh` and make's directory markers. The result is less faithful than
watching the build, so use it for builds you cannot run. [Capture a
complete dry run for `bear
parse sh`](../guides/recipes/dry-run-capture.md) says what gets lost.

## Semantic analysis

From here the processing is the same for every source of events. Bear
checks each executable name against its compiler definitions, which cover
cross-compiler prefixes, version suffixes and launchers such as ccache.
See [Supported compilers](../reference/supported-compilers.md). An event
that names no recognized compiler produces nothing.

A recognized call gives zero, one or several entries:

- most compilers treat each source file as its own translation unit, so
  an invocation naming several sources yields one entry per source,
  each stripped down to look like a command that compiled only that
  file;
- a compiler that always compiles a whole target as one unit (Vala's
  `valac`) collapses to a single entry keyed on the first source, with
  every source kept in its arguments;
- a compiler whose sources depend on each other within one invocation
  (Swift's `swiftc` in whole-module mode) produces one entry per source,
  but every entry keeps the complete invocation's arguments;
- an invocation that only links, or only asks for information
  (`--version`, preprocessing, `--help`), produces no entry at all.

The configuration then applies: it can drop sources by directory or file
name, collapse duplicates, resolve paths, write an arguments array or a
command string, and add entries for header files. See [Configure
Bear](../reference/configuration.md).

## Output

The result is a JSON array of entries in the [Clang JSON Compilation
Database format][jsoncdb], which clangd, clang-tidy and similar tools
read. A run merges the new entries into the existing file: see [How Bear
merges entries into compile_commands.json](how-merging-works.md).

See also [Troubleshooting](../guides/troubleshooting.md) for a database
that came out empty or wrong.

  [jsoncdb]: https://clang.llvm.org/docs/JSONCompilationDatabase.html
