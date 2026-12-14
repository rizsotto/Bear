# Database entries are read as executions

## Context

Semantic mode reads a compilation database as well as an events file.
Each entry is turned into the compiler call it records and goes through
the same steps as an intercepted call, so an unrecognized compiler gives
nothing, as in
[cli-and-config-design](cli-and-config-design.md). An entry is not an
execution, though. It has no environment, its `directory` may be
relative, and it may hold a `command` string instead of an argument
list. Each gap needs one answer.

The environment. An events file records the environment of each call.
A database entry does not. Options considered:

- Use Bear's own environment, as parse-sh mode does. Rejected: the
  output would depend on the shell that runs Bear. A variable such as
  `CPATH` would add flags the producer never saw. Reading a database
  Bear wrote, with environment-derived flags already in its arguments,
  could add them a second time.
- Use an empty environment. Chosen. The database already records what
  the producer ran, and the result depends only on the input and the
  configuration.

A relative `directory`. The Clang specification does not say what it
is relative to. Options considered:

- Bear's current directory. Rejected: the same file would mean
  different things from different places.
- Skip the entry as invalid. Rejected: it throws away an entry Bear can
  place.
- The folder that holds the database file, or the current directory
  for standard input. Chosen. A file then means the same thing from any
  working directory, the rule Bear already uses for relative paths in
  the config file. The resolved directory is written, since Bear has no
  relative format for `directory`
  ([no-relative-directory-format](no-relative-directory-format.md)).

Splitting a `command`. Options considered:

- POSIX shell words everywhere. Rejected: a `command` written with
  Windows quoting, as CMake writes on Windows, would lose its
  backslashes.
- Follow Clang's reader: POSIX shell words on POSIX hosts, the Windows
  command-line rules on Windows. Chosen. Most consumers of a database
  use Clang's reader, so Bear reads a file as they do. A Windows tool
  writes `command` with Windows quoting.

An entry with both `arguments` and `command`. Clang tools accept it and
use `arguments`. Bear already treats it as invalid when it reads the
existing database while appending. Skipping it keeps one rule for every
database Bear reads. The case is rare, so a second rule is not worth
it.

## Decision

A database entry is read as a call with an empty environment, run in
its `directory`, which a relative value takes against the database
file's folder. A `command` is written and split with one rule per host: POSIX shell
words on a POSIX host, the Windows command-line rules on Windows. An entry with both `arguments` and `command` is skipped as
invalid.

## Consequences

- Rewriting a database Bear wrote gives the same database.
- Flags the producer took from its environment are not recovered.
- One quoting rule per host serves the writer, the validator, the tool
  filter and the reader, so a database Bear wrote reads back the same
  on every platform, and Clang's reader gets the same arguments.
- Revisit the entry with both fields if a common producer writes it.

## References

- [input-compilation-database](../requirements/input-compilation-database.md), the requirement this supports
- [output-env-derived-flags](../requirements/output-env-derived-flags.md), the flags an empty environment leaves out
- [cli-and-config-design](cli-and-config-design.md), why one recognition rule serves every mode
- [no-relative-directory-format](no-relative-directory-format.md), why the resolved directory is written
