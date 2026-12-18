# The old run mode names are removed in 5.0, with a pointed error

## Context

Bear 5.0 renames two run modes. `semantic` is now `bear rewrite`, and
`parse-sh` is now `bear parse sh`. The compiler list that `semantic`
printed moved to `bear explain --compilers`. The first plan kept the old
names as documented aliases for a few releases.

5.0 breaks things anyway: the configuration schema changes and the verbs
are renamed. A script that runs 4.x commands has to be touched for 5.0
in any case. Each old name maps one to one to a new command, so the fix
in a script is a plain word swap. The two names were also far less used
than `--append`.

`--append` stays. It dates from 3.x, it shows up in many build scripts
and CI lines that use no configuration file, and dropping it would break
those for no gain.

Options for an old name, once removed:

- Keep it as a documented alias. Rejected: help, man page and
  completions carry two names for one thing for years, and a user who
  copies an old line never learns the new name.
- Keep it as a hidden alias. Rejected: help, man page and completions
  then disagree with what Bear accepts
  ([cli-and-config-design](cli-and-config-design.md)).
- Let it fail as an unknown argument. Rejected for now: the generic
  error says what is wrong but not what to type. A user who upgrades
  from 4.x would have to search for the new name.

## Decision

The old names are not commands in 5.0 and are not listed in the help.
Running one is a usage error (exit `2`) whose message names the command
that replaces it. The code that prints this message is removed after
2027. From then on an old name is an unknown argument like any other.

## Consequences

- Scripts that use an old name fail loudly at the first run after the
  upgrade, with the fix in the message.
- The special message costs a few lines of code. It is tracked for
  removal, so it does not stay forever.
- Revisit the end date only if users still report the old names late in
  2027.

## References

- [cli-exit-codes](../requirements/cli-exit-codes.md), the usage error and its end date
- [cli-and-config-design](cli-and-config-design.md), the wider CLI rules
- [log-parsers-instead-of-ptrace](log-parsers-instead-of-ptrace.md), why `parse` takes a format word
- [append-default-migration](append-default-migration.md), why appending stays
