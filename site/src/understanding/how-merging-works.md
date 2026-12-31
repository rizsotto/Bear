<!-- Diataxis type: explanation -->

# How Bear merges entries into compile_commands.json

Every run that writes a database to a file merges into the file that is
already there: `bear -- make`, `bear rewrite` and `bear parse sh` alike.
New entries go first, the old entries follow, and an old entry is
dropped only when its source file is gone (by default) or a new entry
replaces it. So an incremental build adds to the database, and a build
that compiles nothing leaves it as it was.

## The order decides who wins

Bear puts the new entries before the existing ones, then removes
duplicates and keeps the first of each. Two entries are duplicates when
the fields named by `filter.duplicates` are equal. By default those are
`directory` and `file`. A file you rebuilt with other flags therefore
gets its new entry, and the stale one is gone. The same file built in two
build directories keeps both entries, because the `directory` differs.

Several inputs of `bear rewrite` follow the same rule: an earlier `-i`
comes before a later one, so the earlier one wins a clash. List the
database you trust more first.

## What the merge removes

The merge removes an old entry in two cases:

- A new entry has the same `directory` and `file`.
- The entry's source file does not exist any more
  (`filter.missing_sources`).

It cannot tell a file that was dropped from the build from a file that a
partial build did not touch. A file removed from the Makefile keeps its
entry, and a switch to another build directory leaves both sets. To get
rid of them, replace the database with `--overwrite`.

## What does not merge

Standard output has nothing to merge into. An interrupted build leaves the
existing database as it was. `bear intercept` writes events and replaces
them.

A rewrite in place does not merge either. When the output file is also an
input, as in `bear rewrite -i compile_commands.json`, the database is that
input rewritten, so an entry the rewrite drops is gone.

## Silence

A merge that adds nothing prints nothing. An up-to-date build is the
normal case, not a problem. `RUST_LOG=info` shows one line with the
number of entries kept.

## Where the details are

The flags are in [Command-line options](../reference/command-line.md),
and the keys `filter.duplicates` and `filter.missing_sources` are in
[Configure Bear](../reference/configuration.md#filter). See also [Rewrite,
clean up or merge an existing
compile_commands.json](../guides/recipes/rewrite-a-compilation-database.md)
and [incremental
builds](../guides/recipes/compile-commands-for-makefile.md#incremental-builds).
