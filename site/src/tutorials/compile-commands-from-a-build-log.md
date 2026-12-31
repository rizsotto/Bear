<!-- Diataxis type: tutorial -->

# Recover compile_commands.json from a build log

By the end of this page you will have turned a plain text build log,
with no live build behind it, into a working `compile_commands.json`,
using `bear parse sh` instead of running anything.

Use this for a build you cannot run again: a finished CI job that left
its log, a machine you no longer have, or an hour-long build when you only
need the compiler flags. To run a build under Bear instead, see [Getting
started with Bear](getting-started.md).

## Get a build to reconstruct

Download Lua 5.4.8, a small, dependency-free C project, and extract it:

```sh
curl -LO https://www.lua.org/ftp/lua-5.4.8.tar.gz
tar xzf lua-5.4.8.tar.gz
cd lua-5.4.8
```

## Capture a dry run

Ask `make` to print the commands it would run, without running them,
and save that text to a file:

```sh
make -nw > build.log
```

`-n` prints each recipe line instead of running it. `-w` prints
`Entering directory` lines, which `parse sh` uses to place each command in
its directory.

## Turn the log into a database

```shell
$ bear parse sh -i build.log
bear: warning: line 4: skipped (command substitution)
bear: warning: line 5: skipped (command substitution)
bear: warning: parse sh: 40 command(s) parsed, 2 line(s) skipped
```

Those two warnings point at Lua's own platform-detection recipe, which
runs `` echo Guessing `uname` `` and `` make `uname` `` to pick a
default target: the backticks are shell command substitution, outside
the subset `parse sh` understands, so it skips both lines and says why.
Neither line is a compiler invocation, so nothing is missing from the
result; a skip only costs you an entry when the skipped line was one.
The run still exits 0, because most of the log did parse.

`compile_commands.json` now holds one entry per source file `make`
would have compiled:

```shell
$ grep -c '"file"' compile_commands.json
34
```

and each entry looks like this:

```json
{
  "directory": "/home/you/lua-5.4.8/src",
  "file": "lapi.c",
  "arguments": [
    "gcc",
    "-std=gnu99",
    "-O2",
    "-Wall",
    "-Wextra",
    "-DLUA_COMPAT_5_3",
    "-DLUA_USE_LINUX",
    "-c",
    "-o",
    "lapi.o",
    "lapi.c"
  ],
  "output": "lapi.o"
}
```

`directory` is `src`, not the checkout root: `parse sh` followed the
`Entering directory` lines in the log.

## The same log, read somewhere else

Often the log comes from a build on another machine, or from one that is
gone. Its sources and compilers are not on yours, so tell Bear not to look
for them. To try it, copy the log somewhere else and parse it there:

```shell
$ mkdir ~/handed-a-log
$ cp lua-5.4.8/build.log ~/handed-a-log/
$ cd ~/handed-a-log
$ bear parse sh --no-local-lookups -i build.log
$ grep -m1 '"directory"' compile_commands.json
    "directory": "/home/you/lua-5.4.8/src",
```

The result has the same 34 entries and the same `directory`, which comes
from the log and not from where you run `parse sh`. Without
`--no-local-lookups`, Bear drops every entry whose source file it cannot
find, and here that is all of them. [A log that came from another
machine](../guides/recipes/dry-run-capture.md#a-log-that-came-from-another-machine)
says what else the option changes.

## Limits of reconstructing from text

`parse sh` reads only what the build printed, so the database can miss
commands without any warning, or name the wrong compiler. [Capture a
complete dry run for `bear
parse sh`](../guides/recipes/dry-run-capture.md) has the cases and the
flags to use. Prefer `bear -- make` whenever you can run the build.

## Related pages

- [Generate compile_commands.json for a Makefile
  project](../guides/recipes/compile-commands-for-makefile.md) for
  recursive and incremental builds.
- [Bear produces an empty compile_commands.json](../guides/recipes/empty-compilation-database.md)
  if a database comes out shorter than expected.
- [Recipes](../guides/recipes/index.md) for the other tasks.
