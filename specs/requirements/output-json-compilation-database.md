---
title: JSON compilation database output
status: implemented
---

## Intent

When the user runs Bear on a build, Bear writes a JSON compilation
database (`compile_commands.json` by default) that lists the compiler
calls of the build. Each entry holds the working directory, the source
file, and the compile command. Which calls produce entries, and in what
shape, is owned by `output-compilation-entries`. One malformed entry
never costs the user the rest of the database.

Related contracts have their own owners: how many entries one file may
keep is owned by `output-duplicate-detection`, and how the `file`,
`directory`, and `output` paths are spelled is owned by
`output-path-format`.

## Acceptance criteria

- **Given** a build that compiles one C source file, **when** Bear
  finishes, **then** the output is valid JSON with exactly one entry,
  whose `directory` is the working directory, whose `file` is the
  source, and whose `arguments` start with the compiler.
- **Given** a build script that compiles several C and C++ sources,
  **when** Bear finishes, **then** the output holds one entry per
  source, each with the right compiler (C or C++) in `arguments[0]`.
- **Given** a build that runs no compiler, **when** Bear finishes,
  **then** the output is an empty JSON array `[]`.
- **Given** a build where some sources compile and some fail, **when**
  Bear finishes, **then** the output holds an entry for every attempted
  compilation. The exit code is owned by `cli-exit-codes`.
- **Given** the user sets the output path to `build/commands.json`,
  **when** Bear finishes, **then** that file holds the entries, and no
  `compile_commands.json` is written in the working directory.
- **Given** the default configuration, **when** Bear writes an entry,
  **then** the entry carries the `arguments` array and no `command`
  field.
- **Given** the command-string format is selected and a compiler call
  with the argument `-DNAME="hello"`, **when** Bear writes the entry,
  **then** the entry carries `command` and no `arguments`. The value is
  the argument list joined with the quoting rule of the host, and then
  JSON-encoded. On a non-Windows host that is POSIX shell quoting
  (single- or double-quoted, both are valid), so in the file that
  argument reads `'-DNAME=\"hello\"'` or
  `\"-DNAME=\\\"hello\\\"\"`. On Windows it is the Windows
  command-line quoting, so the argument reads `\"-DNAME=\\\"hello\\\"\"`
  with the quotes escaped by backslashes. JSON-decoding and then
  splitting with the same rule, the one Clang's reader uses on that host,
  gives back the original argument list.
- **Given** an execution whose compiler is spelled `gcc` (a bare name)
  or `/usr/bin/gcc` (a path), **when** Bear writes the entry, **then**
  `arguments[0]` is that spelling, unchanged. The output stage never
  resolves, absolutizes, or rewrites the compiler path. What spelling
  each source observes is owned elsewhere. For the preload mechanism,
  `input-events-format` says the recorded path is absolute or a
  bare name as the caller spelled it. The others are owned by
  `interception-wrapper-mechanism` and
  `input-shell-text`.
- **Given** a new entry that fails validation, **when** Bear writes the
  output, **then** the entry is dropped, an error names its `file`, its
  `directory`, and the reason, the run summary counts it, and the
  entries after it are still written. An entry fails validation when:
  - its `file` or `directory` is empty;
  - it has both `command` and `arguments`, or neither;
  - its `command` cannot be split with the rule of the host (for example
    the unterminated quote in `cc -c "src.c` on a non-Windows host).
- **Given** a build whose entries are all valid but one with an empty
  `directory`, **when** Bear writes the output, **then** the valid
  entries appear unchanged. The exit code is owned by `cli-exit-codes`.
- **Given** a run that writes a database with no entry, **when** Bear
  ends, **then** the database is an empty JSON array `[]`, and one
  warning at the end says that it is empty and why. The run does not fail
  for it (`cli-exit-codes`). The reasons are:
  - the build ran no compiler that Bear recognizes;
  - the input was empty, or held no compiler call that Bear recognizes;
  - there were compiler calls, but none compiled a source file;
  - every candidate entry was dropped. The warning gives the count per
    cause: failed validation, a missing source file, a missing working
    directory, a filter rule, an unrecognized compiler. For missing
    source files it also says that the check can be turned off, and for
    unrecognized compilers that a recognition hint keeps them.
- That warning is the only one about the empty result. A warning another
  requirement asks for about the same cause (an empty input, a count of
  dropped entries) is this line, not a second one. An invalid new entry
  still has its own error.
- **Given** an interrupted build that does not exit `0`, or a run that
  fails with an error of Bear's own, **when** Bear ends, **then** it does not print that
  warning. The message for an interrupted build is owned by
  `output-append`.
- **Given** a run that writes at least one entry and drops at least one
  invalid entry, new, read from a database input, or read from the
  existing database, **when** Bear
  ends, **then** a single warning at the end says how many invalid
  entries were dropped. Entries dropped for a missing source file
  (`output-missing-source-filter`) or a missing working directory
  (`output-path-format`) are not counted in it.
- **Given** combined mode with standard output as the database
  destination, **when** the user runs it, **then** Bear exits with an
  error before the build runs, the error says the database cannot go to
  standard output, and no file named `-` is created.
- **Given** rewrite mode or parse mode with standard output as the
  database destination, **when** the user runs it, **then** the JSON
  database appears on standard output, diagnostics stay on standard
  error, and no file is created, neither one named `-` nor the default
  destination. The database equals the one the same input gives when
  written to a file.
- The streamed write is not atomic. The all-or-nothing rule of
  `output-atomic-write` covers files only.
- **Given** standard output as the database destination, **when** a run
  names neither appending nor overwriting, **then** the database is not
  merged with anything: the default never appends to standard output.
- **Given** standard output as the database destination and appending
  requested explicitly, **when** the user runs rewrite mode or parse mode,
  **then** Bear exits with an error before any input is read, and the
  error says it cannot append to standard output.

## Non-functional constraints

- The output conforms to the
  [Clang JSON Compilation Database specification](https://clang.llvm.org/docs/JSONCompilationDatabase.html).
- Works on Linux, macOS, and Windows.

## Rationale

- [Exit status is not a verdict on the content](../rationale/exit-status-is-not-a-content-verdict.md)
- [Only invalid drops are reported at the end](../rationale/invalid-drops-reported-at-the-end.md)
- [Appending by default, and why the flag came first](../rationale/append-default-migration.md)
