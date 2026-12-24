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

Bear has three kinds of test, each with one job:

- Integration tests check that Bear does what the requirements say. They
  always run, and they have the biggest coverage.
- Dogfooding tests check that each interception mechanism and each
  parse-mode log format works on real build systems, at scale. The maintainer runs them before a release.
- Consumer tests check which database shapes work with which consumer
  tools and versions. The maintainer runs them now and then. They are a
  report, not a gate.

The rule lives in [testing.md](../../.claude/rules/testing.md).

## Consequences

- A check lives in one kind only. Dogfooding does not repeat integration
  checks.
- Consumer results are findings. They go to the task tracker, then to
  rationale entries, and maybe to requirements and integration tests.
- Sampled dogfooding output can become integration fixtures.
- Revisit if the consumer report is never read, or if a consumer result
  needs to gate a release.

## References

- [no-relative-directory-format](no-relative-directory-format.md), an entry shaped by consumer behavior
