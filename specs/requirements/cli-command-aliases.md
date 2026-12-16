---
title: Older command names stay as documented aliases
status: implemented
---

## Intent

Bear 5 renames two run modes: the mode that reads events or a database
is now rewrite mode, and parse-sh mode is now parse mode with the shell
text format. Scripts and CI lines written for the older names keep
working for a few releases. The older names are shown wherever the new
ones are, so help, man page and completions agree, and a user who meets
an older name in a script can look it up.

## Acceptance criteria

- **Given** the older name of rewrite mode with any options rewrite
  mode accepts, **when** Bear runs it, **then** the result, the output
  and the exit code are those of rewrite mode.
- **Given** the older name of rewrite mode asked for the list of
  compilers Bear recognizes, **when** Bear runs it, **then** it prints
  the list that explain mode prints
  ([`cli-explain-executions`](cli-explain-executions.md)).
- **Given** the older name of parse-sh mode with any options parse mode
  with the shell text format accepts, **when** Bear runs it, **then**
  the result, the output and the exit code are those of parse mode with
  that format ([`input-log-parsing`](input-log-parsing.md)).
- **Given** a request for Bear's help, **when** Bear prints it, **then**
  each older name is listed as an alias of its new name. The man page
  and the shell completions list it too.
- An older name prints no deprecation warning. A normal run stays
  silent ([`cli-diagnostic-format`](cli-diagnostic-format.md)).

## Known limitations

- The aliases are kept for a few releases, then removed. The release
  notes announce the removal.

## Rationale

- [Aliases are documented, not hidden](../rationale/cli-and-config-design.md)
- [`parse-sh` stays as an alias of `parse sh`](../rationale/log-parsers-instead-of-ptrace.md)
