<!-- Diataxis type: how-to -->

# Generate compile_commands.json for a Makefile project

Run this from the directory holding the Makefile:

```sh
bear -- make
```

Bear runs `make` as usual and writes `compile_commands.json`, one entry
per compiled source file. The Makefile needs no change. If your project
uses CMake or Meson, see [the home page](../../index.md). For a first run,
with its output, see [Getting started with
Bear](../../tutorials/getting-started.md).

## Autotools: ./configure and make

Run `configure` on its own, then build under Bear:

```sh
./configure
bear -- make
```

This is enough with preload interception, because `configure` only has to
write the Makefile.

In wrapper mode, a step that looks up the compiler on its own has to run
under Bear too, or it never sees the wrapper. [Configure
Bear](../../reference/configuration.md#intercept) says which mode is the
default and how to force one.

```sh
bear -- ./configure
make clean
bear --overwrite -- make
```

`--overwrite` discards `configure`'s throwaway probes (`conftest.c` and
similar). Do not combine the two steps into one Bear run, such as
`bear -- sh -c './configure && make'`: the probes are then recorded with
the real build. See
[Troubleshooting](../troubleshooting.md#the-output-has-extra-entries).

## Incremental builds

Bear records only the commands the build runs, and merges them into the
existing file. So you can build up the database as you work, and a `make`
with nothing to do leaves it as it was:

```sh
bear -- make main.o
bear -- make greet.o
```

To get a database of this build only, build from clean:

```sh
make clean
bear --overwrite -- make
```

[How Bear merges entries into
compile_commands.json](../../understanding/how-merging-works.md) says
what stays and what is replaced, and [Bear produces an empty
compile_commands.json](empty-compilation-database.md) helps when entries
go missing.

## Parallel builds

`bear -- make -j4` needs nothing special and gives the same entries as a
serial build.

## Recursive Makefiles

`make -C` and `$(MAKE)` recursion need no extra flags: each entry gets the
directory it was compiled in. `compile_commands.json` itself is written to
the directory Bear was started from, also when make runs elsewhere, as in
`bear -- make -C libgreet`.

## A build you cannot re-run

When you cannot run the build but can still run make in its tree, feed a
dry run into `bear parse sh`:

```sh
LC_ALL=C make -Bnwk | bear parse sh
```

A dry run can miss commands, so prefer `bear -- make` when you can. See
[Capture a complete dry run for `bear
parse sh`](dry-run-capture.md) for the flags and the limits. For a saved
log, see [Recover compile_commands.json from a build
log](../../tutorials/compile-commands-from-a-build-log.md).

## Where the output goes, and how to change it

Use `-o`/`--output` (see [Command-line
options](../../reference/command-line.md#global-usage)) to write the
database somewhere else:

```sh
bear -o build/compile_commands.json -- make
```

`bear -- make` does not accept `-o -`, because standard output belongs to
the build. The separate [`bear intercept` and `bear
rewrite`](../../reference/command-line.md) steps do.

## Related pages

- [Set up clangd for a project without CMake](clangd-setup.md) for
  pointing your editor at the database.
- [Use Bear with ccache, distcc, or icecc](ccache-distcc-icecc.md) if
  your Makefile calls the compiler through a launcher.
- [Run Bear inside a Docker container](docker.md) if the build runs in a
  container.
- [How Bear works](../../understanding/how-it-works.md).
- [Recipes](index.md) for the other tasks.
