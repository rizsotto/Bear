---
title: Appending to an existing compilation database
status: implemented
---

## Intent

A user who builds in steps, or builds parts of a project at different
times, wants one compilation database that collects the entries of every
Bear run. When appending, Bear merges the new entries with the existing
`compile_commands.json` instead of replacing it. Appending is the
default in every mode that writes the database to a file: combined mode,
rewrite mode and parse mode. It is not the default for intercept
events, and it does not apply to standard output.

## Acceptance criteria

- **Given** an existing database with an entry for `file1.c`, **when** a
  run that is appending compiles `file2.c`, **then** the database holds
  both entries, and the new entry for `file2.c` comes before the existing
  entry for `file1.c`.
- **Given** no existing database, **when** a run that is appending
  compiles `file1.c`, **then** Bear writes a database with only that
  entry, does not fail, and prints nothing about the missing file.
- **Given** an existing database with an entry for `file1.c`, **when** a
  run that names neither appending nor overwriting compiles `file2.c`,
  **then** the database holds both entries, and the entry for `file2.c`
  comes first. Appending is the default.
- **Given** the same setup, **when** the run asks for appending
  explicitly, **then** the result is the same, and Bear prints nothing
  about it.
- **Given** the same setup, **when** the run asks for overwriting,
  **then** the database holds only the entry for `file2.c`. A run that
  asks for overwriting and compiles nothing leaves an empty list.
- **Given** any run that writes a database, **when** it asks for both
  appending and overwriting, **then** Bear reports a usage error and runs
  no build.
- **Given** an existing database and a build that runs no compiler,
  **when** a run that is appending finishes, **then** the existing
  entries are kept unchanged, except those the output filters drop
  (`output-missing-source-filter`).
- **Given** an existing database and a run that is appending and adds no
  entry, **when** the run ends, **then** Bear logs one info-level line
  that says nothing was added and how many entries were kept in which
  file. It says why: the build ran no compiler (combined mode), or the
  input held no compiler call (rewrite mode and parse mode). At the
  default log level Bear prints nothing, unless the database is left with
  no entry (`output-json-compilation-database`).
- **Given** a run that is appending, **when** an existing entry names a
  source file that is missing, **then** the merge drops it
  (`output-missing-source-filter`). Every other existing entry stays,
  including one whose file is no longer part of the build, until a run
  overwrites. Two build directories give two entries per file under the
  default duplicate match.
- How the existing database is read, its invalid entries and a break
  in its JSON included, is owned by `input-compilation-database`. The
  entries it keeps are merged with the new ones.
- **Given** an existing database that cannot be opened (for example,
  read permission is denied), **when** a run that is appending starts,
  **then** Bear reports an error before the build runs and writes no
  output.
- **Given** an existing database and a build that is interrupted, which
  means Bear itself got a termination signal while the build ran, and
  the build does not exit `0`, **when** a run that is appending ends,
  **then** the existing database is unchanged.
- **Given** the same interrupted build, **when** a run that is
  appending ends, **then** Bear prints one warning that the build was
  interrupted and the output is unchanged.
- **Given** the same interrupted build, **when** a run that names
  neither appending nor overwriting ends, **then** the existing database
  is unchanged.
- **Given** the same interrupted build, **when** a run that is
  overwriting ends, **then** the database holds what was captured, and
  Bear prints one warning that the output was replaced with a partial
  result.
- **Given** an interrupted build that still exits `0`, **when** Bear
  ends, **then** the output is published, appending or not. If Bear
  exits `0`, the output was published.
- **Given** a build killed by a signal that did not go through Bear,
  **when** Bear ends, **then** the build is a failed build, not an
  interrupted one, and it publishes.
- **Given** rewrite mode whose output file is also one of its inputs
  (`-i compile_commands.json` with the default output, or
  `-i ./db.json -o db.json`), **when** it runs, **then** Bear does not
  merge the existing output. That file is already read as an input, and
  the database is that input rewritten: an entry the rewrite drops, for
  an unrecognized compiler for example, is gone. Overwriting gives the
  same result. Standard input never names the output, and an output that
  does not exist has nothing to merge.
- Which entry survives when a file is in both the new and the existing
  entries is owned by `output-duplicate-detection`.

## Non-functional constraints

- An interrupted run does not corrupt the database. That is owned by
  `output-atomic-write`.
- A signal that reaches Bear while it writes the output, or in rewrite
  mode or parse mode, is owned by `output-atomic-write`.

## Rationale

- [Latest compilation wins for a rebuilt file](../rationale/duplicate-latest-flags-win.md)
- [Appending by default, and why the flag came first](../rationale/append-default-migration.md)
- [An interrupted build and the output mode](../rationale/interrupted-build-and-output-mode.md)
- [Only invalid drops are reported at the end](../rationale/invalid-drops-reported-at-the-end.md)
- [One home per setting: the CLI and configuration design](../rationale/cli-and-config-design.md)
- [The config schema is the integer 5, and it breaks once](../rationale/config-schema-version.md)
