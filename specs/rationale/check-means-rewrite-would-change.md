# Check means: would a rewrite change this database

## Context

Users want a CI gate that fails when a committed or generated
compilation database has gone stale: dead sources, vendored files,
duplicates, launchers left in. A check needs a definition of "clean",
and each definition has a cost.

Options considered:

- A list of checks of its own (lint rules). Rejected: a second set of
  rules to learn and keep in step with the rewrite, and a finding the
  rewrite cannot fix.
- "Would the rewrite change it", as `prettier --check` asks of the
  formatter. Chosen: the findings are the rewrite's own decisions,
  named by the key that made them, and the fix is always one rewrite.

Exit code: findings exit `3`. Bear's own errors keep `1` and usage
errors `2`, so CI can tell a dirty database from a broken run, and no
existing code changes meaning. No new diagnostic level: findings are
warnings.

Default input: `compile_commands.json`, not standard input. The check
writes nothing to standard output, so it is not a filter, and the
contract file name is the natural thing to check.

## Decision

Check mode reports exactly the changes rewrite mode would make under
the current configuration, exits `3` on findings, and prints the
rewrite command that fixes them.

## Consequences

- A database built with a launcher (a CMake build with ccache) fails
  the check until it is rewritten.
- Every new rewrite stage is a new finding kind for free, and must
  report what it drops and why.
- Entries of unrecognized compilers are findings, because the rewrite
  drops them. A database from a toolchain Bear does not know fails the
  check until a hint names the compiler. They share one warning line.
- A database with no entries is not a finding, since no rewrite changes
  it. The check fails with `1`: it had nothing to check, as for a missing
  file. See
  [exit-status-is-not-a-content-verdict](exit-status-is-not-a-content-verdict.md).

## References

- [cli-check-database](../requirements/cli-check-database.md), the requirement this supports
- [cli-exit-codes](../requirements/cli-exit-codes.md), the exit code
- [cli-and-config-design](cli-and-config-design.md), a verb per product; no fix flag
