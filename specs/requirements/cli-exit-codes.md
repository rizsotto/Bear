---
title: Exit codes by mode
status: implemented
---

## Intent

Shells, CI runners, and parent `make` rules read Bear's exit code to
decide whether a run worked. When Bear runs a build, the exit code
reports the build's result. When Bear runs without a build, it reports
whether Bear could do its own job. It never says whether the database is
good: an empty database does not make a build, a rewrite or a parse
fail. Check mode is the one exception, because a verdict on a database
is its job. This file owns the whole exit-code contract, so a caller
never has to piece it together from the mode requirements.

## Acceptance criteria

| Mode | Outcome | Exit code |
|---|---|---|
| any | help is requested | `0` |
| any | the command line is malformed | non-zero, before any work runs |
| any | the command names a run mode removed in Bear 5.0 | `2`, before any work runs |
| any | an error of Bear's own (an input cannot be read, the output cannot be created or written, the build cannot start) | non-zero |
| combined, intercept | the build exits on its own | the build's code |
| combined, intercept | the build is killed by a signal (Unix) | Bear ends by the same signal, with core dumps turned off |
| combined, intercept | the build ends with an exit code (Windows) | the build's full exit code |
| any | a termination signal reaches Bear while no build runs (Unix) | Bear ends by that signal |
| any | a termination signal reaches Bear while no build runs (Windows) | `0xC000013A` |
| combined, intercept | entries are dropped by output validation | the build's code |
| rewrite, parse | the input is empty, or is understood even when the output is empty | `0` |
| rewrite, parse | non-empty input in which nothing is understood | non-zero |
| check | the inputs hold at least one entry and give no finding | `0` |
| check | the inputs are read and hold no entry at all | `1` |
| check | the inputs are read and give at least one finding | `3` |
| rewrite, parse, check, explain, config | an error of Bear's own | `1` |
| rewrite, parse, check, explain, config | the command line is malformed | `2` |
| explain | the input is read, whatever each execution's outcome, even when nothing in it is understood | `0` |
| explain | the compiler list is printed | `0` |
| config | the starter configuration is printed | `0` |
| config | the effective configuration is printed | `0` |
| config | the configuration cannot be used | non-zero, nothing on standard output |

In every mode that runs no build the error codes are exact: `1` for an
error of Bear's own, `2` for a malformed command line. So in check mode
a caller can tell a stale database (`3`) from a run that failed or had
nothing to check (`1`, `2`). Where the build runs, "non-zero" is all the contract says.

Which command lines are malformed is owned by the mode requirements, for
example [`input-events-format`](input-events-format.md)
for the event-file usage errors.

- **Given** a build that exits `0`, **when** it runs under Bear in
  combined mode, or in intercept mode with an output file, **then** Bear
  exits `0`.
- **Given** a build that exits `42`, **when** it runs under Bear in
  either mode, **then** Bear exits `42`. Codes in the portable range
  (0-255 on Unix) pass through unchanged.
- **Given** a build killed by a signal, so it has no exit code, **when**
  Bear finishes on Unix, **then** Bear ends by the same signal, as the
  build did, and a shell that ran Bear sees the same signal name it would
  see for the build alone. Bear's own core dump is turned off, so the
  shell does not print "(core dumped)" for Bear. A caller that reads the
  exit code sees a non-success status, never `0`. How the signal reaches
  the build is owned by
  [`cli-signal-forwarding`](cli-signal-forwarding.md).
- **Given** a build that exits with a code above 255 on Windows, **when**
  Bear finishes, **then** Bear exits with the build's full exit code.
- **Given** a termination signal that reaches Bear while no build runs,
  **when** Bear ends, **then** it ends by that signal on Unix, and with
  `0xC000013A` on Windows (Ctrl-C or `SIGTERM`).
- **Given** a build that handles a signal that Bear passes on and exits on its own,
  **when** Bear finishes, **then** Bear exits with the build's code, `0`
  included.
- **Given** a build that exits `0` and an output destination that becomes
  unwritable during the build, so the final rename fails, **when** Bear
  finishes, **then** Bear exits non-zero although the build succeeded.
  The write itself is owned by [`output-atomic-write`](output-atomic-write.md).
- **Given** a build that exits `0` but where every candidate entry fails
  output validation, **when** Bear finishes, **then** the database is an
  empty array and Bear exits `0`. The validation rules are owned by
  [`output-json-compilation-database`](output-json-compilation-database.md).
- **Given** rewrite mode reading a conforming events file, **when** it
  runs, **then** Bear exits `0`. This holds when every event is
  understood but yields no valid entry (an event whose working directory
  is empty), and the database is an empty array.
- **Given** rewrite mode reading non-empty input in which every line is
  non-conforming, **when** it runs, **then** Bear exits non-zero.
- **Given** rewrite mode reading a compilation database that holds
  entries but no valid one, or that breaks before its first entry,
  **when** it runs, **then** Bear exits non-zero. A database with at
  least one valid entry is understood, and Bear exits `0` even when no
  entry is written. A database that is an empty JSON array is an
  empty input, and Bear exits `0`. The input is owned by
  [`input-compilation-database`](input-compilation-database.md).
- **Given** parse mode reading shell text with at least one line in
  the supported subset, **when** it runs, **then** Bear exits `0`. This
  holds when the text names no compiler (a lone `mv` line), and the
  database is empty.
- **Given** parse mode reading non-empty shell text in which every line is
  an unsupported construct, **when** it runs, **then** Bear exits
  non-zero.
- **Given** parse mode with any format reading non-empty input in which
  every line is skipped, **when** it runs, **then** Bear exits
  non-zero. The skip rule is owned by
  [`input-log-parsing`](input-log-parsing.md).
- **Given** check mode on a database with one finding, **when** it
  runs, **then** Bear exits `3`. With no findings it exits `0`
  ([`cli-check-database`](cli-check-database.md)).
- **Given** check mode with no input named and no
  `compile_commands.json` in the current directory, **when** it runs,
  **then** Bear exits `1`.
- **Given** check mode on a database that is an empty JSON array,
  **when** it runs, **then** Bear exits `1`. Rewrite mode on the same
  database exits `0`.
- **Given** a build that exits `0` and runs no compiler, **when** Bear
  finishes, **then** the database is an empty array and Bear exits `0`.
- **Given** rewrite mode or parse mode with a named input file that
  does not exist, **when** it runs, **then** Bear exits non-zero.
- **Given** a command line with no build command or with an unknown
  argument, **when** the user runs Bear, **then** it exits non-zero and
  prints the usage or the error before running anything.
- **Given** the name of a run mode that Bear 5.0 removed, **when** the
  user runs it, **then** Bear exits `2` before running anything, and
  the error names the command that replaces it. The removed names are
  not listed in the help. This holds until the end of 2027; after that
  a removed name is an unknown argument like any other.
- **Given** a request for help, for Bear or for one of its modes,
  **when** the user runs it, **then** Bear prints the usage and exits
  `0`.

Whether a run that exits `0` published its output is owned by
[`output-append`](output-append.md).

The skip-and-continue rule for input lines is owned by
[`input-events-format`](input-events-format.md).

## Known limitations

- Nested Bear runs (Bear running under another Bear) are not supported,
  and their exit code is undefined. The exclusion is owned by
  [`cli-signal-forwarding`](cli-signal-forwarding.md).

## Rationale

- [Exit status is not a verdict on the content](../rationale/exit-status-is-not-a-content-verdict.md)
- [End like the build](../rationale/end-like-the-build.md)
- [An interrupted build and the output mode](../rationale/interrupted-build-and-output-mode.md)
- [The old run mode names are removed in 5.0](../rationale/removed-run-mode-names.md)
