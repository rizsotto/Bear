---
title: Compilation database as input
status: implemented
---

## Intent

A user has a compilation database that Bear did not write, from CMake,
Ninja, Meson, a Bazel extractor, or a hand-made script. Or Bear wrote it
in an earlier run. The user wants Bear's output stages on it (filters,
duplicate detection, header entries, path format) and a database
written back, without running the build again. Semantic mode reads such
a database as its input. The user does not say whether an input is a
database or an events file; Bear tells them apart.

Bear takes each entry as the compiler call it records, run in its
`directory`, and treats it as it treats an intercepted call: launchers
dropped, recognition hints applied, flags parsed, entries rebuilt. An
entry whose compiler Bear does not recognize is kept as written, and
only a filter drops it.

## Acceptance criteria

### What Bear accepts

- A database input is a JSON array of objects, as the
  [Clang JSON Compilation Database specification](https://clang.llvm.org/docs/JSONCompilationDatabase.html)
  describes. Each object needs `directory`, `file`, and `arguments` or
  `command`. `output` is optional. Other keys are ignored, and no
  output entry carries them, an entry kept as written included.
- Bear tells a database from an events file
  ([`input-events-format`](input-events-format.md)) by its content,
  never by its file name. An input whose first non-blank character is
  `[` is a compilation database. Any other input is read as an events
  file, and the events rules apply to it. So shell text given to
  semantic mode fails as non-conforming events; shell text is read by
  parse-sh mode ([`input-shell-text`](input-shell-text.md)).
- **Given** an entry whose `directory` is relative, **when** semantic
  mode reads it from a file, **then** the directory is taken against
  the folder that holds that file, and against the current directory
  when read from standard input. The output carries the resolved
  directory.
- **Given** a file named `events.json` that holds a database, **when**
  semantic mode reads it, **then** its entries are read as a database.
- **Given** a file named `compile_commands.json` that holds events,
  **when** semantic mode reads it, **then** the result equals the one
  for the same events under any other file name.
- **Given** a database piped into semantic mode with no input named,
  **when** it runs, **then** Bear reads the database from standard
  input. The standard-input default, the terminal warning and the
  empty-input warning are owned by
  [`input-events-format`](input-events-format.md) and hold for every
  input of semantic mode.
- **Given** a database that is an empty JSON array, **when** semantic
  mode reads it, **then** Bear writes an empty database and prints a
  warning on standard error that the input held no entries. The exit
  code is owned by [`cli-exit-codes`](cli-exit-codes.md).

### Several inputs

- **Given** two inputs, a database with an entry for `a.c` and an
  events file with a compiler call for `b.c`, **when** semantic mode
  reads both, **then** the output holds an entry for each. Each input
  is told apart on its own, so databases and events files mix.
- **Given** several inputs, **when** semantic mode reads them, **then**
  the entries of an earlier input come before those of a later one.
  Which entry survives when two inputs hold the same file is owned by
  [`output-duplicate-detection`](output-duplicate-detection.md): with
  the default match, the entry of the earlier input.
- Standard input may be one of several inputs.
- **Given** several inputs and one that cannot be read, **when**
  semantic mode starts, **then** Bear reports that input, writes no
  output, and the previous output is unchanged
  ([`output-atomic-write`](output-atomic-write.md),
  [`cli-diagnostic-format`](cli-diagnostic-format.md)).

### Entries of a recognized compiler

- The entries Bear writes for an entry of a recognized compiler are the
  entries it writes for the same call intercepted in that `directory`
  ([`output-compilation-entries`](output-compilation-entries.md)), with
  recognition hints applied
  ([`recognition-compiler-names`](recognition-compiler-names.md)) and
  launchers dropped
  ([`recognition-compiler-launchers`](recognition-compiler-launchers.md)).
  The input's `file` and `output` are not used: the new entry takes
  them from the arguments, then formats them
  ([`output-path-format`](output-path-format.md)).
- An entry carries no environment. Bear interprets it with an empty
  one, so no flag in the output comes from Bear's own environment
  ([`output-env-derived-flags`](output-env-derived-flags.md)).
- **Given** the entry
  `{"directory": "/p/build", "file": "../src/a.c", "arguments": ["gcc", "-c", "../src/a.c", "-o", "a.o"], "output": "a.o"}`
  and `/p/src/a.c` present, **when** semantic mode reads it with the
  default configuration, which writes the `output` field, **then** the
  output holds that same entry. The
  relative `file` is taken against `directory` by the filters and the
  missing-source check.
- **Given** an entry whose `command` is `gcc -DNAME="a b" -c a.c`,
  **when** semantic mode reads it with the default configuration,
  **then** the output entry carries the arguments
  `["gcc", "-DNAME=a b", "-c", "a.c"]` and no `command`. A `command` is
  split as POSIX shell words on every platform, the rule
  [`output-json-compilation-database`](output-json-compilation-database.md)
  uses to write one.
- **Given** an entry with the arguments `ccache gcc -c a.c`, **when**
  semantic mode reads it, **then** the output entry's arguments are
  `gcc -c a.c`.
- **Given** an entry with the arguments `cc -E a.c`, which compiles
  nothing, **when** semantic mode reads it, **then** it gives no entry,
  as the same call would in a build.
- **Given** an entry with the arguments `cc -c a.c b.c` and `file`
  `a.c`, **when** semantic mode reads it, **then** the output holds an
  entry for `a.c` and one for `b.c`.
- **Given** a database that Bear wrote, with the sources still present,
  **when** semantic mode reads it with the same configuration, and that
  configuration does not remap paths, **then** the output equals the
  input.

### Entries of a compiler Bear does not recognize

- **Given** the entry
  `{"directory": "/p", "file": "a.c", "arguments": ["iccarm", "--cpu", "Cortex-M4", "a.c", "-o", "a.o"], "output": "a.o"}`,
  no recognition hint for `iccarm`, and `/p/a.c` present, **when**
  semantic mode reads it, **then** the output holds that entry with its
  `directory`, `file`, arguments and `output` as written. Its paths are
  formatted as any entry's ([`output-path-format`](output-path-format.md)).
- **Given** the same entry written with `command` instead of
  `arguments`, **when** semantic mode reads it, **then** the command is
  split into words as above, and the entry is written in the configured
  form.
- **Given** the same entry with `ccache` before `iccarm`, **when**
  semantic mode reads it, **then** the output entry's arguments start at
  `iccarm` and are otherwise as written.
- **Given** the same entry and a recognition hint that names a family
  for `iccarm`, **when** semantic mode reads it, **then** it is parsed
  with that family, as an entry of a recognized compiler.
- **Given** the same entry and a tool exclude list that names `iccarm`,
  **when** semantic mode reads it, **then** it gives no entry. That list
  is owned by [`output-tool-filter`](output-tool-filter.md). No other
  setting keeps or drops an entry for being unrecognized.
- Such an entry passes the source lists
  ([`output-source-filter`](output-source-filter.md)), the
  missing-source check
  ([`output-missing-source-filter`](output-missing-source-filter.md)),
  and duplicate detection
  ([`output-duplicate-detection`](output-duplicate-detection.md)) like
  any other. It gives no arguments to a header entry
  ([`output-header-entries`](output-header-entries.md)).
- **Given** an events file with an `iccarm` call, **when** semantic mode
  reads it, **then** that call gives no entry. Only an entry read from
  a database is kept when its compiler is not recognized.

### Entries and databases Bear cannot read

These rules hold for every database Bear reads: an input of semantic
mode, and the existing database read when appending
([`output-append`](output-append.md)).

- **Given** a database with some invalid entries (complete JSON objects
  that are not valid entries: no `directory`, no `file`, neither
  `arguments` nor `command`, both of them, or a `command` that cannot
  be split as shell words), **when** Bear reads it, **then** Bear skips
  each invalid entry, logs it at the info level, and keeps the valid
  entries. The warning at the end that counts them is owned by
  [`output-json-compilation-database`](output-json-compilation-database.md).
- **Given** a database that is not valid JSON, **when** Bear reads it,
  **then** Bear logs a warning for the break, and one more for the
  entry the break is inside of, if any. The entries read before the
  break are kept, and the entries after it are dropped.
- Whether the run fails, for example when no entry of a database is
  valid, is owned by [`cli-exit-codes`](cli-exit-codes.md).

## Non-functional constraints

- Works on Linux, macOS, and Windows.

## Known limitations

- An entry records no environment. Flags the producer's compiler took
  from the environment (an include path variable, for example) do not
  show up in the output.
- A `command` written with Windows quoting, with backslashes in its
  paths as CMake writes on Windows, is split as POSIX shell words, so
  the backslashes are lost. An entry with `arguments` is not affected.
- An entry with both `arguments` and `command` is skipped, though Clang
  tools accept it and use `arguments`.

## Rationale

- [One home per setting: unrecognized compilers in a database are kept](../rationale/cli-and-config-design.md)
- [Structured input is told apart by content; logs name their format](../rationale/log-parsers-instead-of-ptrace.md)
- [No implicit event-file name: the reading mode takes standard input](../rationale/event-file-defaults.md)
- [Only invalid drops are reported at the end](../rationale/invalid-drops-reported-at-the-end.md)
- [Database entries are read as executions](../rationale/database-entries-read-as-executions.md)
