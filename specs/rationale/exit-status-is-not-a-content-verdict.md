# Exit status is not a verdict on the content

## Context

A build can succeed and leave an empty database: nothing was out of date,
Bear does not know the compiler, or interception did not work. The clang
tools accept `[]` and exit `0`, so nothing downstream notices.

What users do, from public CI files read in December 2026: most run Bear
and never look at the database. Some test it by hand, and part of those
use `test -s`, which `[]` passes. Others tolerate a failed or empty
result on purpose. The reports we found ask for a visible message, for
example [#39](https://github.com/rizsotto/Bear/issues/39). None asks for
a failing exit.

Options considered:

- Fail a build, a rewrite or a parse that gives an empty database.
  Rejected: an empty result can be right, and the caller of
  `bear -- make` reads the status as the status of make. Other tools that
  wrap a build (compiledb, intercept-build, CodeChecker) follow the build
  too.
- A flag on those modes that turns the failure on. Rejected: the check
  verb is that opt-in, and it works on any database.
- Tell users to test the length with `jq`. Rejected as the main answer:
  it is one more tool to install, and hand-written tests are easy to get
  wrong.
- Let check mode pass an empty database, since a rewrite would not change
  it. Rejected: the pass would be the false one users need to avoid.
- Count an empty database as a finding, exit `3`. Rejected: a finding
  comes with a rewrite that fixes it, and none fixes this.
- A flag on check mode that turns the empty test on. Rejected: running
  the check is the opt-in, and those who need the flag would not know it.

## Decision

The exit status says whether Bear did its job: the build's status with a
build, Bear's own errors without one. Only check mode judges content. It
exits `3` when a rewrite would change the database, and `1` when there is
nothing to check. An empty database that Bear writes gives one warning.

## Consequences

- `bear -- make && bear check` proves that the database is not empty and
  not stale. It does not prove that it is complete: Bear has already
  dropped what it could not use. Only the project knows which sources
  should be there.
- A build that runs no compiler is no longer silent, unless appending
  keeps old entries.
- A script cannot tell an empty database from an unreadable one by the
  exit code. If someone needs to accept only the empty one, add an
  opt-out to check mode. That breaks nobody, while a stricter default
  later would.

## References

- [cli-exit-codes](../requirements/cli-exit-codes.md), the requirement this supports
- [cli-check-database](../requirements/cli-check-database.md), the requirement this supports
- [output-json-compilation-database](../requirements/output-json-compilation-database.md), the requirement this supports
- [check-means-rewrite-would-change](check-means-rewrite-would-change.md), what a finding is
- [invalid-drops-reported-at-the-end](invalid-drops-reported-at-the-end.md), what a run that does write entries reports
- [end-like-the-build](end-like-the-build.md), the status of a build
