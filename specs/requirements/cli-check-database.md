---
title: Check whether a rewrite would change a database
status: implemented
---

## Intent

A team commits a compilation database, or a CI job builds one, and
wants to know when it has gone stale under the project's configuration:
sources that are gone, vendored files the rules exclude, duplicates,
launchers left in. Check mode answers one question: would rewrite mode
change this database? It passes when a rewrite would leave the input
alone. Each finding is a change the rewrite would make, with the
configuration rule that decides it. Check mode writes nothing; the fix
is a rewrite, and check mode prints the command line for it.

Check mode has no rules of its own. It checks what the configuration
asks for, and nothing more.

## Acceptance criteria

### Input

- Check mode reads the inputs rewrite mode reads, one or several, told
  apart by content
  ([`input-compilation-database`](input-compilation-database.md),
  [`input-events-format`](input-events-format.md)).
- **Given** no input named, **when** check mode runs, **then** it reads
  `compile_commands.json` in the current directory.
- Check mode reads the configuration file as rewrite mode does, and
  accepts the option for input from another machine
  ([`cli-input-from-another-machine`](cli-input-from-another-machine.md)).
  With it, the stages that option turns off give no findings.
- **Given** inputs that hold no entry at all (an empty JSON array, an
  empty file, or several of them), **when** check mode runs, **then**
  there is nothing to check: Bear prints one error that says so and names
  the input, or the inputs when there are several, and the run fails. It
  is not a finding, because no rewrite fixes it.
- **Given** two inputs, one of them an empty JSON array and the other
  with entries, **when** check mode runs, **then** it checks the entries,
  and the empty one gives no finding and no error.
- **Given** any run of check mode, **when** it ends, **then** every
  input is unchanged and no file is written.

### Findings

A finding is an entry that rewrite mode, run on the same inputs with
the same configuration and writing back in place, would drop, change,
or add. Each one names the entry's file and the deciding configuration
key, with the rule value for a list rule or the reason for a setting.

| Change the rewrite would make | Stage that decides it |
|---|---|
| drops an entry whose source is gone | [`output-missing-source-filter`](output-missing-source-filter.md) |
| drops an entry a source rule excludes | [`output-source-filter`](output-source-filter.md) |
| drops an entry a tool rule excludes | [`output-tool-filter`](output-tool-filter.md) |
| drops a duplicate entry | [`output-duplicate-detection`](output-duplicate-detection.md) |
| drops an entry that misses a required field | [`input-compilation-database`](input-compilation-database.md) |
| drops an entry whose call compiles nothing, or is not a compiler call | [`input-compilation-database`](input-compilation-database.md) |
| drops an entry of a compiler Bear does not recognize | [`input-compilation-database`](input-compilation-database.md) |
| drops a launcher from an entry's arguments | [`recognition-compiler-launchers`](recognition-compiler-launchers.md) |
| writes a path, in the entry's fields or in its arguments, in another format, or remapped | [`output-path-format`](output-path-format.md) |
| adds header entries, with header entries on | [`output-header-entries`](output-header-entries.md) |

A finding is a change to which entries exist, or to the compiler call
an entry describes. A change to an entry's shape only is not a finding:
a `command` that would be written as `arguments`, an `output` field
that would be added, flags that would come from response files.

Entries of a compiler Bear does not recognize share one warning, since a
database can hold many of them for one missing hint. Each such entry
still counts as a finding.

No finding does not mean the database is complete. Check mode sees the
entries that are there, not the compiler calls that never became one.

Criteria:

- **Given** a database with an entry whose source no longer exists,
  **when** check mode runs, **then** it reports that entry, naming the
  missing-source setting and the reason that the source is gone.
- **Given** a database with an entry for `src/vendor/x.c` and a source
  exclude rule for `./src/vendor`, **when** check mode runs, **then** it
  reports that entry, naming the source exclude key and the rule value
  `./src/vendor`.
- **Given** a database with two entries that duplicate detection folds,
  **when** check mode runs, **then** it reports the entry the rewrite
  would drop, naming the duplicate setting.
- **Given** a database with an entry whose arguments start with
  `ccache gcc`, **when** check mode runs, **then** it reports that entry
  and names `ccache` as the launcher the rewrite would drop.
- **Given** a database with an entry whose arguments are `cc -E a.c`,
  which compiles nothing, **when** check mode runs, **then** it reports
  that entry as dropped, with the reason.
- **Given** a database with an entry whose arguments are `gcc -c a.c`
  and a configuration that writes `file` as absolute, **when** check mode
  runs, **then** it reports that the path would be written another way.
- **Given** a database with two entries whose compiler is `iccarm`, and
  no recognition hint for it, **when** check mode runs, **then** both
  count as findings, and one warning gives their number and says that
  naming the compiler in a recognition hint keeps them.
- **Given** the same database and a hint that names a family for
  `iccarm`, **when** check mode runs, **then** neither entry is a finding
  for its compiler.
- **Given** a database with at least one entry, that Bear wrote with the
  current configuration, with every source present, **when** check mode runs, **then** it
  reports nothing and prints nothing.

### Output

- Each finding is one warning line on standard error, except that
  entries of unrecognized compilers share one
  ([`cli-diagnostic-format`](cli-diagnostic-format.md)). Standard output
  stays empty.
- **Given** a run with findings, **when** check mode ends, **then** the
  last line is a plain summary, neither a warning nor an error: the
  number of findings, the number of entries checked, and the rewrite
  command line that fixes them.
- **Given** a run whose only findings are entries of unrecognized
  compilers, **when** check mode ends, **then** the summary points to a
  recognition hint and gives no rewrite command line, because the rewrite
  would delete those entries.
- **Given** one database input, **when** check mode prints the fix
  command line, **then** it is a rewrite of that database in place.
- **Given** several database inputs, **when** check mode prints the fix
  command line, **then** it is a rewrite that reads the same inputs.
- **Given** an events file as an input, from a file or from standard
  input, **when** check mode reads it, **then** it is a malformed command
  line.

### Exit code

- No findings: `0`. Findings: `3`. Nothing to check, Bear's own errors
  and malformed command lines never exit `3`. The contract is owned by
  [`cli-exit-codes`](cli-exit-codes.md).

## Rationale

- [Exit status is not a verdict on the content](../rationale/exit-status-is-not-a-content-verdict.md)
- [Check means: would a rewrite change it](../rationale/check-means-rewrite-would-change.md)
- [A verb per product; no fix flag](../rationale/cli-and-config-design.md)
