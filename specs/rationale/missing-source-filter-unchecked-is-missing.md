# A source the filter cannot check counts as missing

## Context

The missing-source filter asks the file system whether each source
file exists. The answer is yes, no, or an error: access denied on a
parent directory, a path through a file that is not a directory, or an
I/O error from a network file system.

The filter used to keep the entry on an error. That made build
sandboxes a problem. The Nix sandbox on macOS answers access denied for
paths outside the build, even when they do not exist. Inside it the
filter kept entries it should drop, and the tests that use made-up
absolute paths failed there
([#731](https://github.com/rizsotto/Bear/pull/731)).

Keeping on an error protects nothing real. In combined mode and intercept
mode Bear runs as the user who ran the compiler, in the same sandbox, at
about the same time. If Bear cannot check the file, the compiler could
not read it either, and clangd running as that user cannot open it.
For input from another machine the user turns local lookups off, so the
check does not run.

Three options were considered:

- Keep on any error. This is the old rule, with the sandbox problem
  above.
- Drop on access denied and not-a-directory, keep on I/O errors. A
  network file system that fails for a moment then does not trim old
  entries while appending. It was not chosen. The build fails on the
  same mount, and a mount that is gone gives "not found", which is
  dropped anyway. The rule protects only a half-working mount, and
  is harder to state and test.
- Drop on any error. Chosen.

## Decision

The filter keeps an entry only when the file system confirms that the
source exists. Any error counts as missing.

## Consequences

The rule is the same on every platform and in every sandbox, and tests
need no special paths.

A short I/O error on a network file system, while appending, drops the
old entries on it. An incremental build does not bring them back. A
clean build does. Revisit if users report this.

## References

- [output-missing-source-filter](../requirements/output-missing-source-filter.md), the requirement this supports
- [missing-source-filter-default-on](missing-source-filter-default-on.md), why the filter is on by default
- [input-from-another-machine-switch](input-from-another-machine-switch.md), the option that turns the check off
- [#731](https://github.com/rizsotto/Bear/pull/731), the pull request that found the sandbox case
