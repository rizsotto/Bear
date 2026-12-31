# One home per setting: the CLI and configuration design

## Context

Bear has grown flags, config keys and subcommands one request at a time.
Several upcoming changes touch all three: appending by default, new
verbs to read an existing database, a configuration file with a new
layout, and a ruleset for what to drop. Without one rule, each change
adds its own flag, its own default and its own file name. This entry
holds the rule and the options that were turned down.

This is the 5.0 design. The linked requirements and entries describe
the current behavior until the change that moves each one lands. The
append default has landed.

Forces:

- A committed config file must mean the same thing on every machine.
- A script must be able to say what it means, so a default can change.
- Users read the file, the man page and `--help`. Each extra spelling is
  one more thing to keep in sync.

### Three homes for a setting

- The command line holds this run: what to run, where data comes from
  and goes to, intent that changes run to run.
- The config file holds the project: compilers, filters, formats,
  headers. A teammate on any OS would want the same value.
- `--set KEY=VALUE` is a one-off override of any key in the file, for
  a CI line or an experiment.

Every file Bear writes is named on the command line, or it is
`compile_commands.json`. Config never names an output path. This extends
[event-file-defaults](event-file-defaults.md).

### `--set` is the only override

`--set` takes YAML, repeats, and a list value replaces the whole list.
No flag mirrors a config key. Options turned down:

- A per-stage flag for each key (`--duplicates`, `--exclude`). Rejected:
  every key would have two spellings, and the docs and completions would
  grow with the schema.
- Scalar or list (`exclude: ./vendor`). Rejected: two spellings for one
  thing.
- A list-append form (`key+=[...]`). Rejected: a second list operator for
  a rare need. Revisit if users ask.
- Environment variable interpolation in the file (`to: ${HOST}`).
  Rejected: the file would stop meaning one thing. The machine value
  comes in with `--set`.
- A `--remap` flag for the container case. Rejected for the same reason
  as any key flag. The one-step recipe passes the host path with `--set`.
- A list position in a key (`recognize[0].as`). Rejected: a position
  changes when the list changes. Set the whole list instead.
- Deep merge of a map value. Rejected: it is a second merge rule next
  to "a list replaces". A map value replaces the whole section. To
  change one key, use a dotted key.
- A relative `base` given as an override. Rejected: `base` has one rule,
  it is absolute. `--set base=$PWD` covers the need.
- Accepting `--set` in the run that lists the compilers. Rejected: that
  run reads no configuration, so the override would be ignored silently.

### An entry's settings sit under its own fields

The children of `entry` are the fields of a database entry: `directory`,
`file`, `arguments`, `output`. A user thinks in those names, so the key
for a field is where the user looks for it. Each one is a section, even
with one key in it, so a later key is not a breaking change. `paths` is
the one child that is not a field. It holds what applies to every path
of the entry. Options turned down:

- Grouping by kind of setting (`entry.paths` for formats, `entry.fields`
  for the rest). Rejected: the groups are Bear's words, and the settings
  of one field were in two places.
- A plain value for a one-key field (`file: relative`, `output: true`).
  Rejected: the same place would mean a format in one field and "write
  it" in another, and a second key would break the file.
- `remap` next to the fields (`entry.remap`). Rejected: the other
  children are nouns, and `paths` says what the rules act on.
- Remap rules per field (`entry.file.remap`). Rejected: the fields and
  the paths in the arguments live in one tree and move together. It
  would also need a rule for which list wins, and for which one the
  argument paths follow. Revisit if a user has a case.

### Files are never merged

Bear reads one file: the one named with `-c`, else the first one found
walking up from the current directory, else the user config directory,
else the built-in defaults. Merging a user file under a project file (as
clangd does) was rejected. It adds a second place to debug and needs
`config show` to track where each value came from. Includes, profiles
and per-path `If:` blocks were rejected for the same reason. Revisit if
users ask for a machine-wide setting such as the socket.

### Relative paths start at the config file

Relative paths in the file start from the directory that holds the
config file, as in `.gitignore` and `.clang-format`. They mean the same
from any working directory, out-of-source builds included. An optional
`base` overrides that directory and must be absolute. `--set` values
start from the current directory. A working-directory anchor was
rejected: a committed file would mean different things from `build/` and
from the root.

### A verb per product, and a flag never changes the product

When the thing written to `-o` or to stdout changes, it is a new verb.
A flag may add a separate file (`--link-steps`) or change the encoding.
It may not pick the product. This is the reason
[parse-sh-producer](parse-sh-producer.md) gave against a flag that picks
events or database output, applied to every verb. So checking a database
is its own verb, not a mode of the rewriting verb. Options turned down:

- `rewrite --check`. Rejected: the product would become findings and an
  exit code instead of a database.
- `--fix` on the check verb. Rejected: the fix is the rewriting verb,
  and the check prints the line to run. In-place rewrite needs no
  overwrite flag, because the output is also an input.
- `config check` and `config lint`. Rejected: `config show` already
  validates the file, and lint-style notes need data, which the check
  verb reads.

A renamed verb gets no alias, hidden or documented. A hidden alias
would make help, man page and completions disagree. The verbs renamed
in 5.0 give a usage error that names the new verb, for a limited time
([removed-run-mode-names](removed-run-mode-names.md)).

### A filter drops only what a list names

A filter drops only entries that an `include` or `exclude` list names.
Leave the list out and it drops nothing. No such list has a default, so
there is no "replace or extend the default" question: a list you write is
the whole list. The two filters that are not lists, duplicates and
missing sources, keep their defaults. They keep the database true to the
build: one entry per file, no entry for a file that is gone. So a file
with no filter section still drops stale and duplicate entries. The docs
say it in terms of lists.

One job, one home. Recognition hints say what a program is, filters say
what to drop. A filter never stops a program being wrapped, and a hint never
drops an entry.

Recognition is a separate job from filtering, and one rule serves every
mode: a call or entry whose compiler Bear does not recognize gives
nothing. A database entry is read as the call it records, so it follows
the rule a captured call follows. Keeping unrecognized entries as
written was tried and rejected. It made `rewrite` answer differently
from `bear -- make` for the same compiler, and it kept entries Bear
could not parse, so header entries and flag handling skipped them. To
keep one, the user names its compiler family in a `recognize` hint,
which is the one home for that question. A `keep_as_is` or `verbatim`
switch was rejected for the same reason: it would be a second answer to
a question the hint already answers. Silent loss is the cost of this
rule, so a run that dropped such entries prints one warning with the
count and the hint to use, and each entry is logged at the info level.

There is no list that keeps only named tools. The tools a build runs
are an open set with many spellings, so a keep-list would silently drop
every one the user did not foresee. Deciding which programs count is
recognition's job, not a filter's.

Source rules do not depend on order: the deepest path wins. The reasons
are in [source-filter-deepest-path-wins](source-filter-deepest-path-wins.md).

Flag stripping and adding (`-march=*`, extra flags for a consumer) is not
a config key. The database records what ran. A consumer fixes its own
view, for example clangd `CompileFlags: Remove`. Dropping a tool's
entries stays in scope, since that removes entries and changes none.

### Config errors and the schema break

The meaning changes above cannot fit the old schema. The break and the
version rule are in [config-schema-version](config-schema-version.md).
Every config error names the file it came from, or the `--set` key,
because walk-up discovery can pick a file the user did not expect.

A `config migrate` command was rejected: each user runs it once. Revisit
if people get stuck.

## Decision

A setting lives in one of three homes: the command line, the config file,
or `--set`, which overrides any key in the file and is the only override.
Each product has its own verb, and no flag changes which product is
written. A filter drops only what a list names, source rules resolve by
the deepest path, files are never merged, and the schema breaks once, at
5 ([config-schema-version](config-schema-version.md)).

## Consequences

- Adding a config key adds no flag. Docs, completions and `--help` stay
  small.
- A script that needs a value from the environment builds the `--set`
  argument itself.
- Users who relied on rule order or on a compiler `ignore` flag must
  convert their file once.
- A reader who asks "why no `--fix`, `--remap` or `config migrate`" finds
  the answer here. Reopen one only with new evidence.

## References

- [cli-configuration-file](../requirements/cli-configuration-file.md), config discovery
- [output-append](../requirements/output-append.md), the append default
- [input-compilation-database](../requirements/input-compilation-database.md), one recognition rule when a database is read
- [output-source-filter](../requirements/output-source-filter.md), the source filter
- [output-duplicate-detection](../requirements/output-duplicate-detection.md), a default filter that is not a list
- [output-missing-source-filter](../requirements/output-missing-source-filter.md), a default filter that is not a list
- [event-file-defaults](event-file-defaults.md), the rule that files are named on the command line
- [parse-sh-producer](parse-sh-producer.md), why a flag must not pick the product
- [source-filter-deepest-path-wins](source-filter-deepest-path-wins.md), the decision on source rule precedence
- [config-schema-version](config-schema-version.md), the one schema break and the version rule
- [append-default-migration](append-default-migration.md), the append default and the flag that names the old one
