# Path remapping runs last

## Context

A database captured in a container names paths such as `/src/a.c`. On
the host the project lives elsewhere. Remapping rewrites path prefixes.
Where it runs in the pipeline decides what the other stages see.

Options considered for the order:

- Remap first. Rejected: in the container the filters and the
  missing-source check would test host paths that do not exist there,
  and drop every entry.
- Remap after every stage that reads the file system, and before
  duplicate detection. Chosen: filters see the build's paths, which
  exist where the build ran. Duplicate detection reads no file system,
  and after remapping a new `/src/a.c` and an old host entry for the
  same file meet as one.

Options considered for remapping while appending:

- Always allow it. Rejected: from the second container run on, the
  old entries carry host paths that do not exist in the container, so
  the missing-source check drops them all.
- Always reject it. Rejected: the two-step recipe (capture raw in the
  container, rewrite on the host with input from another machine)
  merges safely, and so does a first run.
- Reject it only in a run that reads the file system and finds a
  non-empty existing database. Chosen.

Other options:

- A command-line flag for the rules. Rejected: one home per setting
  ([cli-and-config-design](cli-and-config-design.md)). The one-step
  container case passes the host path with a one-off override.
- Environment variables inside the rule. Rejected: the file would stop
  meaning one thing.
- A relative replacement resolves against the configuration file's
  directory, so a committed rule from `/src` to `.` works on every
  machine.

## Decision

Remapping runs after the stages that read the file system and before
duplicate detection. Remapping while appending is rejected only when
it would drop the old entries. The two-step recipe is the documented
one.

## Consequences

- The one-step container recipe needs the overwrite option on every
  run.
- Filters are written against the build's paths, not the remapped ones.

## References

- [output-path-format](../requirements/output-path-format.md), the requirement this supports
- [output-source-filter](../requirements/output-source-filter.md), filters see paths before remapping
- [input-from-another-machine-switch](input-from-another-machine-switch.md), the host step
