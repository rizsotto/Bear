# Only invalid drops are reported at the end

## Context

Bear drops entries from the output for several reasons. Most drops used
to print a warning. On a big build the console is full of the build's
own output, so a warning in the middle of it is lost. The user does not
see it.

Not every drop is a problem. A source file or a working directory that
is gone when Bear writes the entry is usually a configure probe:
autoconf deletes its `conftest` files, and CMake deletes its
`try_compile` scratch directories. An entry for such a file is of no
use, so dropping it is the intended result. Warning about it on every
run would teach users to ignore Bear's warnings.

An invalid entry is different. An invalid entry in the existing
database means part of a file the user kept was lost. A new invalid
entry means Bear, or the events file it read, produced something that
is not a valid entry. Most causes are bugs in Bear.

Options considered:

- Keep a warning per drop. Not chosen: it is noise for the expected
  drops and lost in the build output for the real ones.
- Log every drop at the info level with no summary. Not chosen: a run
  that loses a few entries out of many would look clean.
- Count every drop in the summary, missing files included. Not chosen:
  autoconf and CMake projects would show the warning on most runs.

## Decision

Log drops for a missing source file or working directory at the info
level. Report a new invalid entry as an error. Log an invalid entry in
the existing database at the info level. When the run writes any
entries, end with one warning that counts the invalid drops.

## Consequences

The warning comes last, where a user who scrolls back finds it first.
The expected drops stay quiet, and the full detail is still there at
the info level.

The exit code does not change; validation drops never affect it.

Revisit if users report entries lost for a missing file that they
expected to keep.

## References

- [output-json-compilation-database](../requirements/output-json-compilation-database.md), the requirement this supports
- [output-append](../requirements/output-append.md), the requirement this supports
- [input-compilation-database](../requirements/input-compilation-database.md), the requirement this supports
- [output-path-format](../requirements/output-path-format.md), the requirement this supports
- [missing-source-filter-default-on](missing-source-filter-default-on.md), why missing sources are dropped at all
