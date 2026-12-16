---
title: Finding and reading the configuration file
status: accepted
---

## Intent

A user who keeps a configuration file next to the project, or one for
all projects in the user's own configuration directory, expects Bear to
find it without being told. A user who names a file on the command line
expects that file and no other. A file Bear cannot use stops the run
before any work starts, so a typo never turns into a silently different
database.

The file holds the project: how to watch the build, what a program is,
what to drop, the shape of each entry, and header entries. Each job has
one home in the file. The file means the same thing in every run mode.

## Acceptance criteria

Which file is used:

- **Given** a file named on the command line, **when** Bear runs,
  **then** it reads that file, and no file found by search is read.
- **Given** a file named on the command line, **when** it is named before
  or after the run mode, **then** it is read the same. The file may be
  named once. Naming it twice is a malformed command line.
- **Given** no file named on the command line, **when** Bear runs,
  **then** it searches for a file named `bear.yml`: first in the
  directory Bear runs in, then in each directory above it up to the file
  system root, then in the user's configuration directory (on Unix the
  XDG base directory, on Windows the local and then the roaming
  application data directory), each directly and in a `Bear`
  subdirectory. The first file found is used. The man page lists the
  exact locations.
- **Given** a `bear.yml` only in a parent of the directory Bear runs in,
  **when** Bear runs, **then** the parent's file is read.
- **Given** a `bear.yml` in the directory Bear runs in and another in a
  parent, **when** Bear runs, **then** the nearest one is read.
- **Given** a `bear.yml` in the directory Bear runs in and another in
  the user's configuration directory, **when** Bear runs, **then** only
  the one in the directory Bear runs in is read. Files are never
  merged.
- **Given** a `bear.yml` in a parent of the directory Bear runs in and
  another in the user's configuration directory, **when** Bear runs,
  **then** only the parent's file is read.
- **Given** an environment variable that names a configuration
  directory but is set to an empty value, **when** Bear searches,
  **then** the variable counts as unset.
- **Given** no file named and none found, **when** Bear runs, **then**
  the built-in defaults apply and no diagnostic says so.
- **Given** a request for the list of compilers Bear recognizes
  ([`cli-explain-executions`](cli-explain-executions.md)), **when** it
  runs, **then** no configuration file is read, and naming
  one, or giving a one-off override, is a malformed command line.

The schema version:

- **Given** a file that names the supported schema version, written as
  a number or as a string of the same digits, **when** Bear runs,
  **then** the file is accepted. The man page shows the value.
- **Given** a file that names a Bear 4 schema version, **when** Bear
  runs, **then** it exits non-zero before any work starts. The
  diagnostic names the file, says it is from Bear 4, and prints the
  address of the migration guide.
- **Given** a file that names a schema version newer than the one Bear
  reads, **when** Bear runs, **then** it exits non-zero before any work
  starts. The diagnostic names the file, says the file needs a newer
  Bear, and names the schema version this Bear reads.
- **Given** a file that names any other schema value, **when** Bear
  runs, **then** it exits non-zero before any work starts. The
  diagnostic names the file and says what to write instead.
- **Given** a file that names no schema version, **when** Bear runs,
  **then** it exits non-zero before any work starts, and the diagnostic
  names the file.

A file Bear cannot use:

- **Given** a file named on the command line that does not exist or
  cannot be read, **when** Bear runs, **then** it exits non-zero before
  any work starts, and the diagnostic names the file.
- **Given** a file found by search that is not valid YAML, or does not
  match the configuration format, **when** Bear runs, **then** it exits
  non-zero before any work starts, and the diagnostic names the file.
  A broken file is never skipped in favor of the next location.
- **Given** a file with a key Bear does not know, at any level, **when**
  Bear runs, **then** it exits non-zero before any work starts. The
  diagnostic names the file and the full path of the key, and suggests
  the known key with the closest spelling when one is close.
- **Given** a setting whose value is not one of its allowed values,
  **when** Bear runs, **then** it exits non-zero before any work
  starts. The diagnostic names the file and the setting, and lists the
  allowed values.
- Every diagnostic about the configuration names the file the value
  came from. A value given as a one-off override on the command line is
  named by that override instead.

Relative paths in the file:

- **Given** a relative path or pattern in a file, **when** Bear applies
  it, **then** it starts from the directory that holds the file. This
  holds for a file named on the command line and for a found file
  alike, so a file in a parent of the directory Bear runs in means the
  same from any subdirectory.
- **Given** a file that sets an absolute base directory, **when** Bear
  applies a relative path or pattern from it, **then** it starts from
  that directory instead.
- **Given** an absolute path, or a pattern that starts with `**`,
  **when** Bear applies it, **then** the base directory is not used.
- **Given** a file found in the user's configuration directory that
  holds a relative path or pattern and sets no base directory, **when**
  Bear runs, **then** it exits non-zero before any work starts. The
  diagnostic names the file and the setting that is missing.
- **Given** a relative path or pattern given as a one-off override on
  the command line, **when** Bear applies it, **then** it starts from
  the directory Bear runs in, even when a base directory is set.

One-off overrides:

- **Given** a one-off override of a setting on the command line,
  **when** Bear runs, **then** the override applies on top of the
  configuration Bear would otherwise use: the named file, the found
  file, or the built-in defaults when there is none. It is accepted
  before or after the run mode. Files are never merged.
- **Given** an override whose value is a list or a mapping, **when**
  Bear applies it, **then** the whole list or section is replaced.
  Settings next to it keep their values.
- **Given** an override whose value is empty or `null`, **when** Bear
  applies it, **then** the setting is as if the file left it out: it has
  its default, and a list of rules is off.
- **Given** the same setting overridden twice, **when** Bear applies
  them, **then** the last one wins.
- **Given** an override of a key Bear does not know, at any level,
  **when** Bear runs, **then** it exits non-zero before any work
  starts. The diagnostic names the override and the full path of the
  key, and suggests the known key with the closest spelling when one is
  close. The key is checked before the value is read.
- **Given** an override whose value is not one of the setting's allowed
  values, **when** Bear runs, **then** it exits non-zero before any work
  starts. The diagnostic names the override and lists the allowed
  values.
- **Given** an override whose value is not valid YAML, **when** Bear
  runs, **then** it exits non-zero before any work starts. The
  diagnostic names the override.
- **Given** a relative base directory given as an override, **when**
  Bear runs, **then** it exits non-zero before any work starts. The
  diagnostic names the override.
- **Given** an override with no separator between the key and the
  value, or with an empty key, **when** Bear runs, **then** the command
  line is malformed.
- **Given** an override that names a position in a list, **when** Bear
  runs, **then** it exits non-zero before any work starts, as for a key
  Bear does not know.

What a file leaves out:

- **Given** a file that leaves out a list of rules (the source lists,
  the tool exclude list, path remapping) or header entries, **when**
  Bear writes the database, **then** that rule is off: nothing is
  dropped, added or remapped for it.
- **Given** a file that leaves out any other setting, **when** Bear
  runs, **then** the setting has its default. Duplicate detection
  (`output-duplicate-detection`) and the missing-source filter
  (`output-missing-source-filter`) are such settings, so a file with no
  filter settings still drops duplicate entries and entries for missing
  sources.
- **Given** a list of rules written in the file, **when** Bear applies
  it, **then** the list is used as written. No list of rules has a
  default, and Bear adds no item to one.

Same meaning everywhere:

- **Given** a file with a bad interception setting, **when** Bear runs
  in a mode that does not run the build, **then** it exits non-zero
  before any work starts. A setting that has an effect only when Bear
  runs the build is still checked in the other run modes.
- **Given** a relative path or a name pattern in the list of extra
  programs for the wrapper mechanism to wrap, **when** Bear loads the
  file, **then** it exits non-zero and the diagnostic names the file and
  the setting. The list holds names and absolute paths.
- The file holds no setting for output paths, for appending, for input
  from another machine, or for the log level. These belong to the
  command line, and a key for one is a key Bear does not know.
- No setting lets the user name flags to add to, remove from, or change
  in an entry. A setting may drop whole entries (`output-tool-filter`,
  `output-source-filter`).

The exit code is owned by [`cli-exit-codes`](cli-exit-codes.md), and
the diagnostic format by [`cli-diagnostic-format`](cli-diagnostic-format.md).
Which settings a valid file may hold, and what each does, is owned by
the requirement of the behavior it configures.

## Known limitations

- Whether a diagnostic gives the line number of the bad value is not
  settled.

## Rationale

- [One home per setting: the CLI and configuration design](../rationale/cli-and-config-design.md)
- [The config schema is the integer 5, and it breaks once](../rationale/config-schema-version.md)
