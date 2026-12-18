# Read log lines lossily and drop the carriage return

## Context

Parse mode reads logs from other machines
([`input-log-parsing`](../requirements/input-log-parsing.md)). Such logs
can hold a stray byte that is not UTF-8, or CRLF line ends. The strace
reader already decoded lossily and trimmed every trailing CR and LF. The
shell text reader failed the whole run on a bad byte, and a CR stayed in
the line, so a CRLF continuation or a heredoc end never matched.

Options:

- Fail the run on a bad byte. Rejected: one stray byte in a long build
  log would throw away every other command.
- A per-format strict or lossy setting. Rejected: it keeps two policies
  for one kind of input, and the user has no reason to want strict.

## Decision

Both formats share one reader. A byte-level `io::Read` adapter replaces
bad bytes with U+FFFD and drops CRs before an LF and at the end of the
input. A line layer on top splits lines, drops the LF, and counts
physical lines from 1.

## Consequences

Both formats treat bad bytes and CRLF the same way. An entry can hold
U+FFFD where the real path had another byte. That is the cost of not
failing.

## References

- [input-log-parsing](../requirements/input-log-parsing.md), the requirement this supports
