# The config schema is the integer 5, and it breaks once

## Context

The config file names a `schema` version. Today it is a string such as
`"4.2"`. The 5.0 design changes what some keys mean, so old files must
be told apart from new ones. This entry holds the version rule.

This is the 5.0 design. The linked requirements describe the current
behavior until the change that moves each one lands.

Three meaning changes cannot fit the old schema (the reasons are in
[cli-and-config-design](cli-and-config-design.md)):

- Source rules lose their order. The deepest path decides.
- Excluding a compiler no longer stops Bear wrapping it. The filter
  drops its entries.
- A recognition hint must say what the tool is.

An old file that still parses would run, and would mean something
else. That is worse than an error.

Spreading the changes over several releases, one version each, was
rejected: users would convert the same file three times. The break
ships with the append default
([append-default-migration](append-default-migration.md)) and the
unknown-key error, so users take one break.

## Decision

The schema is the integer `5`. A file that names `"4.2"` (or any
other version Bear does not support) gets one error. It points to
the migration page.

After 5, new keys or modes never bump the version. A new mode is a
new value. An older Bear already rejects a key it does not know, or a
value not in its list, and names it. Bear 4.x lacks that error for
keys, which is why 5 must break. Only a change to the meaning of an
existing key can justify a new version, and that needs its own entry
here.

## Consequences

- Users convert their file once, by hand, with the migration page.
  A `config migrate` command was rejected (see
  [cli-and-config-design](cli-and-config-design.md)).
- A committed file stops working for teammates on an older Bear the
  day one person converts it. The error says which version Bear
  supports, so they know to upgrade. This cost is accepted for one
  break.
- A file written for 5 that uses a newer key fails on an older 5.x
  with the unknown-key error. That is intended.

## References

- [cli-configuration-file](../requirements/cli-configuration-file.md), the unsupported-version criterion
- [output-append](../requirements/output-append.md), the append default shipped with the break
- [cli-and-config-design](cli-and-config-design.md), the meaning changes and the rejected `config migrate`
- [append-default-migration](append-default-migration.md), the flag that names the old default
