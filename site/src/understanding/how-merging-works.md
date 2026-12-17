<!-- Diataxis type: explanation -->

# How Bear merges entries into compile_commands.json

Every run that writes a database to a file merges into the file that is
already there: `bear -- make`, `bear rewrite` and `bear parse sh` alike.
New entries go first, the old entries follow, and an old entry is
dropped only when its source file is gone (by default) or a new entry
replaces it. Nothing a build did not touch is lost, so an incremental
build adds to the database and a build that compiles nothing leaves it
as it was.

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
partial build did not touch, so it keeps every old entry whose source
still exists. A file removed from the Makefile keeps its entry. A switch
from one build directory to another leaves both sets. Replacing the
database instead of merging is the way to get rid of them: `--overwrite`
replaces the file with what this run produced.

## What does not merge

Standard output has nothing to merge into. An interrupted build leaves the
existing database as it was. `bear intercept` writes events and replaces
them. The man page has the details of each.

A rewrite in place does not merge either. When the output file is also an
input, as in `bear rewrite -i compile_commands.json`, the database is that
input rewritten, so an entry the rewrite drops is gone. Tools such as
compiledb merge in place by default; Bear does not.

## Silence

A merge that adds nothing prints nothing. An up-to-date build is the
normal case, not a problem. `RUST_LOG=info` shows one line with the
number of entries kept.

## Where the details are

The flags are in [Command-line options](../reference/command-line.md),
and the keys `filter.duplicates` and `filter.missing_sources` are in
[Configure Bear](../reference/configuration.md#filter). To work with
existing databases, see [Rewrite, clean up or merge an existing
compile_commands.json](../guides/recipes/rewrite-a-compilation-database.md).
For rebuilding and starting over, see
[Generate compile_commands.json for a Makefile project](../guides/recipes/compile-commands-for-makefile.md#incremental-builds).
