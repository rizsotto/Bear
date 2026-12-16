<!-- Diataxis type: how-to -->

# Find out why a file is missing from compile_commands.json

Capture the build once with `bear intercept`, pick the execution that
compiles the file, and pipe it to `bear explain`:

```sh
bear intercept -o events.json -- make
jq -c 'select(.arguments | index("src/vendor/v.c"))' events.json | bear explain
```

`bear explain` reads the execution in the context the build recorded: its
working directory, its environment and its `PATH`. It writes no
database. The last lines say what happened to the file:

```
execution    gcc -c -DX=1 src/vendor/v.c -o v.o
directory    /project
environment  recorded
compiler     /usr/bin/gcc as gcc (by name)
passes       preprocessing..assembling
arguments
  gcc                         compiler
  -c                          flag          stops at assembling
  -DX=1                       flag          configures preprocessing
  src/vendor/v.c              source        passes preprocessing..assembling
  -o v.o                      output        written by the last pass
  -I /opt/inc                 flag          configures preprocessing; from environment variable CPATH
entry        no: file src/vendor/v.c, dropped by filter.sources.exclude "vendor"
not run      duplicate detection, missing-source check
```

Read the block from the top:

- No block at all: the build never ran the compiler for that file. Check
  the build, not Bear.
- `not a compiler call`: Bear did not take the program for a compiler.
  Name its family with a `recognize` item in the
  [configuration](../../reference/configuration.md).
- `compiler ... as <family>` names how Bear chose the family: a
  configured item, the `--version` probe, or the file name.
- `dropped by <key> "<value>"` names the configuration key and the item
  that dropped the entry.

The check for a missing source file and the detection of duplicate
entries do not run in `bear explain`, and the output says so. If the
entry shows `yes` here and the file is still missing from the database,
one of those two stages dropped it. See
[Bear produces an empty compile_commands.json](empty-compilation-database.md).

## A database from another machine

`bear explain` also reads a compilation database. A database entry holds
no environment, so the block says `environment  not recorded`. For input
that comes from another machine, add `--no-local-lookups`, so Bear runs
no program of this machine to identify a compiler.

## One command

To try a command line in the current directory and with your own
environment, give it after `--`:

```sh
bear explain -- gcc -c a.c
```

Its context is not the build's, so use recorded events for a bug report.

The JSON form, `--json`, is not stable yet. See the
[command-line options](../../reference/command-line.md) and
[Recipes](index.md).
