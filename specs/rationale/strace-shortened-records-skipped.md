# Shortened strace records are skipped

## Context

strace shortens long strings and argument lists unless told not to,
and marks the cut with `...`. A build's include paths and defines are
often longer than its default limit. Options considered:

- Keep the exec with the arguments as printed. Rejected: an entry with
  a cut `-I/very/long/pa...` is wrong, not imperfect, and tools that
  read it fail in ways that look like Bear bugs.
- Fail the run. Rejected: parse mode is best effort per run; one bad
  record should not lose the rest.
- Skip the exec with a warning, and print the recording recipe once
  after the warnings. Chosen: the user learns both what was lost and
  how to record a full log.

A failed exec (`ENOENT` while `make` searches `PATH`) is not a command
that ran, so it is dropped with no warning: warning about it would make
every normal log noisy.

An environment entry that strace shortened is treated differently from
an argument. A cut value gives a wrong flag, so the variable is dropped.
A missing variable is a smaller harm than a skipped exec, and Bear warns
about it when the variable matters to the build. The exec stays, since
its arguments are whole.

## Decision

An exec that strace shortened gives no entry and a warning. One
closing warning counts them and shows how to record the build in full.

## Consequences

- A log recorded with the default limits may lose many entries, but
  says so and says how to fix it.

## References

- [input-strace-log](../requirements/input-strace-log.md), the requirement this supports
- [input-log-parsing](../requirements/input-log-parsing.md), the best-effort rule
- [log-parsers-instead-of-ptrace](log-parsers-instead-of-ptrace.md), why Bear reads a tracer's log
