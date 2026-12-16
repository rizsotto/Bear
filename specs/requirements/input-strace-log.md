---
title: Compilation database from an strace log
status: implemented
---

## Intent

Some executions hide from the preload mechanism: statically linked
tools, setuid programs, builds that scrub the environment. A user on
Linux records the build with `strace` following child processes and
hands the log to parse mode with the strace format. Bear rebuilds each
exec the log shows as an execution, in the working directory and
environment the process had, and writes the database.

Unlike shell text, the log records what really ran. Where strace cut
the record short, Bear skips the exec rather than write a wrong entry,
and tells the user how to record a complete log.

The mode shape and the best-effort rule are owned by
[`input-log-parsing`](input-log-parsing.md).

## Acceptance criteria

### Executions

- **Given** a log line of an `execve` call that succeeded (it returned
  `0`), **when** parse mode reads it, **then** it gives one execution:
  the program path, the argument list and, when the log holds it, the
  environment, as strace printed them, with strace's escapes decoded.
- **Given** an `execve` call that failed (`= -1 ENOENT`, as when `make`
  searches `PATH`), **when** parse mode reads it, **then** it gives
  nothing and no warning.
- **Given** an `execve` call split by strace into an unfinished line and
  a resumed line of the same process, **when** parse mode reads both,
  **then** they are joined into one call. An unfinished call that never
  resumes is skipped with a warning.
- **Given** a log of `gcc -c a.c` that also holds lines of other system
  calls, signals and process exits, **when** parse mode reads it,
  **then** those lines give nothing and no warning, and the database
  holds one entry for `a.c`.
- **Given** a line that is not strace output, **when** parse mode reads
  it, **then** it is skipped with a warning.
- For an strace log, "every line is skipped"
  ([`input-log-parsing`](input-log-parsing.md)) means every exec
  record is skipped, or the log holds none. Lines of other system calls
  do not count.

### Working directory

- **Given** a process that changes its directory and then runs
  `gcc -c a.c`, **when** parse mode reads the log, **then** the entry's
  directory is the directory the process changed to.
- The first process of the log starts in the caller-set initial working
  directory, or the directory Bear runs in
  ([`input-log-parsing`](input-log-parsing.md)).

- A child process starts in its parent's directory at the time of the
  fork. Bear knows the parent from the fork and clone records in the
  log.
- A directory change by file descriptor is followed when the log shows
  the path behind the descriptor.
- **Given** an exec whose directory Bear cannot tell, **when** parse
  mode reads the log, **then** it is skipped with a warning naming the
  line, and gives no entry.

### Environment

- **Given** a log that holds the environment of each exec and an exec
  with `CPATH=/opt/inc`, **when** parse mode reads it with
  environment-derived flags on, **then** the entry holds the include
  flag for `/opt/inc` ([`output-env-derived-flags`](output-env-derived-flags.md)).
- Bear's own environment never adds flags to an entry from an strace
  log.

- **Given** a log that does not hold the environment of its execs,
  **when** parse mode reads it, **then** each exec gets an empty
  environment, and Bear prints one hint that shows how to record the
  environments.

### Shortened records

- **Given** an exec whose argument list or an argument in it strace
  shortened (shown with `...`), **when** parse mode reads it, **then**
  it is skipped with a warning naming the line, and gives no entry.
- **Given** a log in which execs were skipped because strace shortened
  them, **when** parse mode ends, **then** after the skip warnings it
  prints one warning that counts those execs and shows how to record
  the build so strace does not shorten them. A log with no such skip
  prints no such warning.
- **Given** an exec whose environment has an entry strace shortened,
  **when** parse mode reads it, **then** the exec is kept, the shortened
  variable is dropped, and every complete variable stays. The
  environment holds only the variables that matter to the build, as for
  intercepted executions.
- **Given** a dropped variable that matters to the build, **when** parse
  mode reads its exec, **then** it prints a warning that names the line
  and the variable. A dropped variable that does not matter to the build
  gives no warning.

## Non-functional constraints

- strace runs on Linux only, so the logs come from Linux builds. Bear
  reads them on every host it supports.

## Known limitations

- Fidelity is bounded by what the user recorded. An exec strace did not
  follow, or a log cut short, gives no entry.

## Rationale

- [Read a tracer's log instead of adding ptrace](../rationale/log-parsers-instead-of-ptrace.md)
- [Shortened strace records are skipped](../rationale/strace-shortened-records-skipped.md)
