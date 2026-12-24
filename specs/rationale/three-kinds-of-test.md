# Three kinds of test, each with one job

## Context

The dogfooding harness grew. It began as a check that Bear works on real
build systems. Over time it also repeated checks the integration tests
already make (append, signals, remap), and it tried to test consumer
tools such as clang-tidy against the output.

The consumer checks were weak there. clang-tidy does not flag a missing
or wrong `file` (it infers a command from a neighbouring entry), so a
bad entry can pass unnoticed. Real projects also pass
noisy flags, so a tool failure does not say which part of the database
was at fault.

Options considered:

- Consumer assertions inside the integration tests. Rejected: tool
  versions drift, and a new clangd release would break CI for a reason
  that is not a Bear bug. The tools are also not installed in CI.
- Consumers inside the dogfooding tests. Rejected: they test other
  tools on noisy real flags, they are slow, and they do not flag a wrong `file`.
- One big harness for everything. Rejected: it has the cost of all three
  jobs on every run, and a failure does not say which job broke.

## Decision

Bear has three kinds of test besides unit tests: integration, dogfooding
and consumer. Each has one job, and a check lives in one kind only. Who
runs what, and what each kind owns, is in
[testing.md](../../.claude/rules/testing.md).

## Consequences

- Consumer results are findings, not a gate: they feed the task tracker,
  then rationale, then maybe requirements and integration tests.
- Revisit if the consumer report is never read, or if a consumer result
  needs to gate a release.

## References

- [no-relative-directory-format](no-relative-directory-format.md), an entry shaped by consumer behavior
