<!-- Diataxis type: how-to -->

# Gather clang -MJ fragments into compile_commands.json

Compile with `-MJ`, then pipe the fragments into `bear rewrite`:

```sh
find build -name '*.o.json' -exec cat {} + | bear rewrite --overwrite
```

`clang -MJ <path>` writes one JSON object per compiled file, followed by a
comma. Add the flag to the build's compile flags, with a path that is
unique per object, for example `-MJ $@.json` in a Makefile rule. A fixed
path in `CFLAGS` makes every compile overwrite one file, and only the
last entry is kept. For a CMake project, use CMake's own export instead
(see [CMake](cmake.md)). The
`cat` joins the fragments, and `bear rewrite` reads the joined text as a
compilation database. The comma after the last object is fine, and so is
an empty fragment file. Bear does not walk directories or expand globs
itself: `find` picks the files.

Fragments are entries, so they go through the same steps as any other
input: Bear recognizes the compiler, applies the `recognize` hints and
the filters from the [configuration](../../reference/configuration.md),
and writes the result. A fragment left over from a source file that is
gone is dropped by `filter.missing_sources`, which is on by default.

## Keeping the old database

`--overwrite` replaces `compile_commands.json`. Leave it out to merge the
fragments into the existing file, which is the default. See [Command-line
options](../../reference/command-line.md#bear-rewrite).

## When the input is refused

A fragment without its comma, other than the last, is an input error, and
so is a run that mixes fragments with event lines. Bear reports it and
writes nothing. Only files that `-MJ` wrote belong in the pipe, so keep
the `find` pattern to the fragment names.

Back to the [recipe index](index.md). To record the compiler calls of a
build without changing its flags, see [Generate compile_commands.json for
a Makefile project](compile-commands-for-makefile.md).
