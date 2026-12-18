---
title: Compilation database from a build log
status: implemented
---

## Intent

A user has a log of the commands a build ran or would run: the text
`make -n` prints, or the log of a tracer such as strace. The user wants
a compilation database from it without running the build under Bear.
Parse mode reads such a log. The user names the log format; Bear never
guesses it.

The commands found in the log go through the same recognition and
output stages as intercepted executions. The database is the mode's
only product. Parsing is best effort: Bear skips what it cannot read
and says so, and never guesses at what it skipped.

Each format has its own requirement for which lines become executions:

| Format | Owner |
|---|---|
| shell text | [`input-shell-text`](input-shell-text.md) |
| strace log | [`input-strace-log`](input-strace-log.md) |

## Acceptance criteria

### Mode shape

- **Given** parse mode with no format named, or a format Bear does not
  know, **when** the user runs it, **then** the command line is
  malformed, and the message lists the formats. The exit code is owned
  by [`cli-exit-codes`](cli-exit-codes.md).
- The input is never sniffed. A log given under the wrong format gives
  skip warnings or an empty database, not another format's result.
- Every format reads its log from standard input by default, or from a
  named file.
- The database follows the same output contracts as the other modes
  that write one ([`output-json-compilation-database`](output-json-compilation-database.md),
  [`output-append`](output-append.md),
  [`output-atomic-write`](output-atomic-write.md), and the rest of the
  `output-` set). The default destination is `compile_commands.json`.
- A format whose log does not record where the build started takes a
  caller-set initial working directory. Without one, it is the
  directory Bear runs in.
- Every format accepts the option for input from another machine
  ([`cli-input-from-another-machine`](cli-input-from-another-machine.md)).
- Configuration shapes recognition, duplicate detection, filtering and
  formatting as in the other modes. It never changes how the log is
  parsed.
- The mode offers no view of the executions it rebuilt. A command that
  is not a compiler call gives no entry and no diagnostic.

### Reading lines

- Every format reads the log line by line. Bytes that are not valid
  UTF-8 are replaced with U+FFFD and the line is still read. They are
  not an error.
- Trailing carriage returns are not part of the line, so CRLF logs read
  as LF logs.
- A line number in a warning counts physical lines, from 1.
- **Given** a log line with a byte that is not valid UTF-8, **when**
  parse mode runs, **then** the line is read with U+FFFD in place of the
  byte, and the run does not fail for it.
- **Given** a log whose lines end in CRLF, **when** parse mode runs,
  **then** it gives the same result as the same log with LF line ends.

### Best effort

- Per run: a line Bear cannot use is skipped with a warning on standard
  error that names the input, the line number, and the reason. The run
  goes on. Warnings are shown by default
  ([`cli-diagnostic-format`](cli-diagnostic-format.md)).
- Per skip: a skip covers the command it is in, or the rest of its line,
  or the whole line, as each format's requirement says. It never reaches
  back to an earlier command on the line that Bear read in full. Bear
  never writes an entry from a guess at text it could not fully read.
- **Given** a log in which at least one line is read, **when** parse
  mode runs, **then** it exits `0`, also when no entry is written.
- **Given** a non-empty log in which every line is skipped, **when**
  parse mode runs, **then** it reports each line and the run fails. The
  exit code is owned by [`cli-exit-codes`](cli-exit-codes.md).

## Rationale

- [Read a tracer's log instead of adding ptrace](../rationale/log-parsers-instead-of-ptrace.md)
- [Read log lines lossily and drop the carriage return](../rationale/log-lines-read-lossily.md)
- [parse-sh produces a database, not events](../rationale/parse-sh-producer.md)
- [A skip never reaches back, and an unknown directory skips commands](../rationale/skips-never-reach-back.md)
