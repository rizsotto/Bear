<!-- Diataxis type: how-to -->

# Troubleshooting

What to do when Bear runs but the result is not what you expected: an
empty or short `compile_commands.json`, entries with the wrong flags, or
a build that behaves differently under Bear than without it. If the
database is completely empty, start with [Bear produces an empty
`compile_commands.json`](recipes/empty-compilation-database.md).

## Enable debug logging

Before investigating anything else, re-run the build with debug
logging on standard error:

```sh
RUST_LOG=debug bear -- <build command>
```

The log shows which executables were intercepted, how each was
classified, and why an entry was or was not written. Include it when you
report a problem.

## The output is missing entries

If the database was built from dry-run text by `bear parse sh` rather
than from a build run under Bear, the entries are missing from the text
itself: go to [Capture a complete dry run for `bear
parse sh`](recipes/dry-run-capture.md) instead.

Otherwise the causes are those of an empty database, but partial. The
most common one is `--overwrite` (see [Command-line
options](../reference/command-line.md#global-usage)): the run replaces the
output, so earlier entries are gone. Without it Bear merges, and building
in steps just works:

```sh
bear -- make module_a
bear -- make module_b
```

Two cases lose entries because the build cannot reach the report
socket.

- A build step runs as another user while Bear does not run as root.
  The socket allows only the user who runs Bear. Set
  [`intercept.socket.access`](../reference/configuration.md#intercept)
  to `all`.
- A build step hides `/tmp`, in a private mount namespace for example.
  Point `XDG_RUNTIME_DIR` or `TMPDIR`, or
  [`intercept.socket.dir`](../reference/configuration.md#intercept),
  at a directory the step can see.

A build that deletes the report socket, by cleaning `/tmp` for example,
makes Bear end with `cannot reach the report socket` and write no
output. Point the socket at a directory the build leaves alone, as
above.

An interrupted build adds nothing to a merged database, unless it handles
the interrupt and exits `0`. Ctrl-C leaves the database as it was, and
Bear warns that the output is unchanged. With `--overwrite`, the same
Ctrl-C replaces the database with a partial one. See [exit
status](../reference/exit-status.md#notes).

### A file you know is compiled twice shows up once

A project can compile the same source file more than once. zlib compiles
each source for its static library and again with `-fPIC -DPIC` for the
shared one. The database keeps only the first, because the default
`filter.duplicates` compares only `directory` and `file` (see [Configure
Bear](../reference/configuration.md#filter)). To keep both, add
`arguments`:

```yaml
schema: 5
filter:
  duplicates:
    - directory
    - file
    - arguments
```

Keep `directory` in the list. Without it, a `util.c` in two
subdirectories, compiled with the same flags, counts as one file and one
entry is dropped. Matching on `arguments` also has a cost: a larger
database, in which clangd and most other tools still pick one entry per
file.

## The database from a dry run is empty or missing directories

`bear parse sh` records only what the text contains. Capture the dry run
again with the flags that print everything:

```sh
LC_ALL=C make -Bnwk | bear parse sh
```

[Capture a complete dry run for `bear
parse sh`](recipes/dry-run-capture.md) has the cases that no flag fixes
and how to read the skip report.

For a log from another machine, Bear may have dropped entries whose
sources are not on this one. Pass `--no-local-lookups` (see [a log that
came from another
machine](recipes/dry-run-capture.md#a-log-that-came-from-another-machine)).

## The output has duplicate entries

Entries are duplicates only when every field in `filter.duplicates`
matches. Bear keeps the first one: within a run the build's first call,
across merged runs the newest. The default match is `directory` and
`file`; [Configure Bear](../reference/configuration.md#filter) lists the
fields. If that drops calls you want to keep, see [A file you know is
compiled twice shows up once](#a-file-you-know-is-compiled-twice-shows-up-once).

## The output has extra entries

There are two causes, with different fixes.

**Merging across runs.** An old entry stays while its source file exists,
even when the build no longer compiles it (see [How Bear merges
entries](../understanding/how-merging-works.md)). To drop the entries of
deleted files, run a build that does nothing:

```sh
bear -- true
```

This relies on `filter.missing_sources`, which is on by default. If it is
not enough, rebuild from clean with `--overwrite`:

```sh
make clean
bear --overwrite -- make -j4
```

A second build directory also gives extra entries, because each directory
keeps its own entry per file.

**A configure step.** A single Bear run that also runs `configure`, such as
`bear -- sh -c './configure && make'` or a Makefile that re-runs it,
records its probe compiles (`conftest.c` and friends). The trim run above
removes them once the probe files are deleted. Or keep the two apart and
give the build run `--overwrite`:

```sh
bear -- ./configure
make clean
bear --overwrite -- make -j4
```

In preload mode the first line can be a plain `./configure`. In wrapper
mode it has to run under Bear. A `filter.sources` rule that excludes the
probe files works too.

## The build behaves differently with Bear

**Usually harmless**: extra lines in the build's own output, such as a
loader warning about `libexec.so`, or additional environment variables
Bear sets for its own bookkeeping. These do not change what gets
compiled.

**Worth reporting as a bug** if the build's actual result changes: a
different binary, a step that fails only under Bear, or output written
to an unexpected place. Two places to check first, since they are the
things Bear adds to the build environment:

- the `.bear/` wrapper directory in wrapper mode, in case the build
  system has its own use for a directory of that name in the working
  directory;
- environment variables Bear sets for interception
  (`LD_PRELOAD`/`DYLD_INSERT_LIBRARIES` in preload mode, a modified
  `PATH` in wrapper mode), in case the build inspects or forwards its
  environment in a way that is sensitive to them.

Report these with `RUST_LOG=debug` output attached.

## LD_PRELOAD errors

```
ERROR: ld.so: object '.../libexec.so' from LD_PRELOAD cannot be preloaded: ignored.
```

This means the dynamic linker could not find or load `libexec.so` at
the path `bear-driver` expects, relative to its own location
(`../$INTERCEPT_LIBDIR/libexec.so`, `lib` by default). Check that Bear
was built and installed with the same `INTERCEPT_LIBDIR` value (see
[Bear on Linux](../platforms/linux.md)). The warning does not stop the
build or fail Bear, but the database misses the compiler calls of
subprocesses (see [Bear produces an empty
compile_commands.json](recipes/empty-compilation-database.md#the-preload-library-failed-to-load)).

### glibc version errors in cross-compilation

```
.../libexec.so: version `GLIBC_2.33' not found (required by .../libexec.so)
```

Here the linker finds `libexec.so`, but the library needs a newer glibc
than the process it is injected into has. It happens when the build runs
compilers from a cross-compilation SDK whose sysroot has an older glibc
than the host Bear was built on. The intercepted command fails, so it is
missing from the database without a warning from Bear.

Compare the highest glibc version Bear's preload library requires
against the highest the SDK's libc provides:

```sh
# Highest glibc version Bear's preload library requires
strings <prefix>/libexec/bear/lib/libexec.so | grep -oE 'GLIBC_[0-9.]+' | sort -V | tail -1

# Highest glibc version the SDK toolchain's libc provides
strings /path/to/sdk/sysroot/lib/libc.so.6 | grep -oE 'GLIBC_[0-9.]+' | sort -V | tail -1
```

`objdump` reports the same requirement more precisely, if it is
available:

```sh
objdump -T <prefix>/libexec/bear/lib/libexec.so | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail
```

If Bear's library requires a newer version than the SDK provides, use a
Bear linked against a glibc no newer than the SDK's, for example one
built on such a host.

## Getting help

1. Check `bear --version` against the [latest
   release](https://github.com/rizsotto/Bear/releases/latest);
   distribution packages are often old, see [Install
   Bear](../installation.md).
2. Run with `RUST_LOG=debug` and read the output.
3. Search [existing
   issues](https://github.com/rizsotto/Bear/issues?q=is%3Aissue).
4. Check [How Bear works](../understanding/how-it-works.md) if the
   behaviour itself is the surprise.
5. Open a new issue with the debug log and your platform (OS, Bear
   version from `bear --version`, and build system).

See also the [Recipes](recipes/index.md) index and the platform notes for
[Linux](../platforms/linux.md), [macOS](../platforms/macos.md),
[Windows](../platforms/windows.md), and [BSD](../platforms/bsd.md).
