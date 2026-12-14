# Database entries are read as executions

## Context

Semantic mode reads a compilation database as well as an events file.
Each entry is turned into the compiler call it records and goes through
the same steps as an intercepted call. Why unrecognized compilers are
kept as written is in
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

- Windows quoting when Bear runs on Windows. Rejected for now: Bear
  writes `command` with POSIX quoting on every platform, so a file Bear
  wrote would not read back the same on Windows. It also needs a second
  tokenizer.
- POSIX shell words everywhere, with the tokenizer parse-sh mode uses.
  Chosen. A `command` written with Windows quoting, as CMake writes on
  Windows, loses its backslashes. That is a known limitation; an entry
  with `arguments` is not affected.

An entry with both `arguments` and `command`. Clang tools accept it and
use `arguments`. Bear already treats it as invalid when it reads the
existing database while appending. Skipping it keeps one rule for every
database Bear reads. The case is rare, so a second rule is not worth
it.

## Decision

A database entry is read as a call with an empty environment, run in
its `directory`, which a relative value takes against the database
file's folder. A `command` is split as POSIX shell words on every
platform. An entry with both `arguments` and `command` is skipped as
invalid.

## Consequences

- Rewriting a database Bear wrote gives the same database.
- Flags the producer took from its environment are not recovered.
- Windows databases that use `command` lose backslashes. Revisit on a
  user report, together with how Bear writes `command` on Windows.
- Revisit the entry with both fields if a common producer writes it.

## References

- [input-compilation-database](../requirements/input-compilation-database.md), the requirement this supports
- [output-env-derived-flags](../requirements/output-env-derived-flags.md), the flags an empty environment leaves out
- [cli-and-config-design](cli-and-config-design.md), why unrecognized compilers are kept
- [no-relative-directory-format](no-relative-directory-format.md), why the resolved directory is written
- [parse-sh-single-tokenizer](parse-sh-single-tokenizer.md), the tokenizer that splits `command`
