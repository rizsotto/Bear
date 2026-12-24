---
paths:
  - "**/*.rs"
  - "tests/**"
---

# Test conventions

Where tests live and how to write them.

## Kinds of test

Besides unit tests, Bear has three kinds of test. Each has one job. A check lives in one kind
only. Why: [three-kinds-of-test](../../specs/rationale/three-kinds-of-test.md).

- **Unit tests**: next to the code (`#[cfg(test)] mod tests` at the
  bottom of the `.rs` file). A unit test that protects a requirement
  carries the same tag as an integration test.
- **Integration tests** (`tests/integration`): does Bear do what the
  requirements say? They always run, in CI, and have the biggest
  coverage: append, signals, check, remap, parsers on fixtures. Each test
  is tagged `// Requirements: <id>`; the linkage rules and the harness are
  in `tests/integration/CLAUDE.md`.
- **Dogfooding tests** (`tests/dogfooding`): does Bear work on real build
  systems? Each interception mechanism (preload, wrapper) and each
  parse-mode log format (strace, shell text) runs on real projects and
  must give the expected database, at scale. The maintainer runs them
  before a release, on a host with Podman. They are not in CI and not in
  the devcontainer. They do not repeat what the integration tests cover. Their sampled output can
  become integration fixtures.
- **Consumer tests** (`tests/consumer`): which database
  shapes work with which consumer tools (clangd, clang-tidy) and
  versions? The maintainer runs them now and then. They are not a gate.
  The result is a report. It feeds the task tracker, then rationale
  entries, then maybe requirements, then integration tests. A requirement
  says what Bear emits. Which tools accept it belongs in rationale.

Where does my test go?

1. One function, no process: unit test, next to the code.
2. Needs the built `bear` binary to show a requirement holds: integration
   test.
3. Needs a real project or a real build system: dogfooding test.
4. Asks whether a tool accepts a database shape: consumer test.

## Style

- **Name the system under test `sut`, and what it returns `result`.** `sut`
  is the thing the test exercises, such as the struct instance. A free
  function has nothing to bind: call it directly. What the act step
  computes binds to `result`, so every test reads the same way:
  `let result = sut.convert(input); assert_eq!(result, expected);`. A
  fixture is scaffolding, not the system under test: it binds to
  `fixture`, never `sut`.
- **Separate prepare from execute and verify.** Structure each test as
  arrange / act / assert: set up `sut` and its inputs first, then produce
  `result`, then assert on it. Keep the three phases visually distinct
  (blank lines, or `// arrange` / `// act` / `// assert` comments when it
  aids reading).
- **Drive input-only variations from a table.** When several tests differ
  only in their inputs and expected outputs, do not copy-paste the test
  body. Collect `(input, expected)` tuples in a list and loop over them,
  asserting once per case. Include the case input in the assertion message
  so a failure says which row failed.
- **Prefer value factories.** Build test inputs and expected values with
  small named helper functions rather than inline literals, so each case
  reads as intent ("a relative source file in a subdir") rather than as
  raw data.
- **Fixtures.** When three or more tests in a file share on-disk
  scaffolding (temp dirs, fake binaries, wired-up structs), extract a
  `mod fixture` builder struct inside the `#[cfg(test)]` block that owns
  every `TempDir` so paths stay valid for the test's lifetime.
- **Mock doubles.** Annotate a trait that needs a test double with
  `#[cfg_attr(test, mockall::automock)]` on the trait definition; hand-write
  a mock only for a composed trait that `automock` cannot express.
