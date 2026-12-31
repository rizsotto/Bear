---
title: Path format for file and directory fields
status: implemented
---

## Intent

The [JSON compilation database specification](https://clang.llvm.org/docs/JSONCompilationDatabase.html)
allows paths that are absolute or relative to the entry's directory.
Tools that read the database want different forms. Some need absolute
paths, some work better with relative ones, and some need symlinks
resolved. Bear lets the user choose the path format of the `directory`
field and of the `file` field.

## Acceptance criteria

Four formats are supported for `file`, and all but the relative one for
`directory`:

| Format | Result |
|---|---|
| as is (the default) | the path exactly as interception observed it |
| absolute | the path made absolute; it need not exist on disk |
| relative (`file` only) | the path relative to the entry's directory |
| symlink-resolving | symlinks followed and `.` and `..` removed; the path must exist when the output is written |

- **Given** a build run from `/home/user/project` that compiles
  `src/main.c`, **when** both fields use the default format, **then**
  `directory` and `file` are written as interception observed them,
  with `file` as `src/main.c`.
- **Given** an event that records the working directory as the relative
  path `build`, while Bear runs from `/home/user/project`, **when**
  `directory` uses the absolute format, **then** `directory` is
  `/home/user/project/build`. The `directory` field is the working
  directory of the compiler call, formatted with itself as the base.
- **Given** a source given as `/home/user/project/src/main.c` and a
  directory of `/home/user/project`, **when** `file` uses the relative
  format, **then** `file` is `src/main.c`. The `file` field is resolved
  against the already formatted `directory`.
- **Given** `/a/b/one.c` compiled from `/a/b` and `/a/c/two.c` compiled
  from `/a/c`, **when** `directory` is absolute and `file` is relative,
  **then** the entries are `/a/b` with `one.c` and `/a/c` with `two.c`.
- **Given** a configuration that selects the relative format for
  `directory`, **when** Bear starts, **then** it exits non-zero before
  any work starts, and the diagnostic names the setting and the
  absolute format as the alternative.
- **Given** a source reached through a symlink, **when** `file` uses the
  symlink-resolving format, **then** `file` is the real path.
- **Given** a build on Windows, **when** a field uses the
  symlink-resolving format, **then** the path has no `\\?\`
  extended-length prefix (issue #683).
- **Given** a source that no longer exists when the output is written,
  and the missing-source check turned off, **when** `file` uses the
  symlink-resolving format, **then** Bear logs a warning and writes the
  path as interception observed it. With the check on, the entry is
  dropped instead (owned by
  [`output-missing-source-filter`](output-missing-source-filter.md)).
- **Given** a working directory that no longer exists when the output is
  written, **when** `directory` uses the symlink-resolving format,
  **then** the entry is dropped. The drop is logged at the info level,
  counted in the run summary, and part of the warning when every entry is
  dropped (owned by `output-json-compilation-database`).
- **Given** a build run from `/home/user/project` that compiles
  `src/main.c` to `obj/main.o`, with the `output` field on, **when**
  `file` uses the relative format, **then** `output` is `obj/main.o`.
  The `output` field always uses the format of `file`.
- **Given** the same build where `obj/main.o` was deleted before the
  output is written, **when** `file` uses the symlink-resolving format,
  **then** `file` is the real path, and `output` falls back to
  `obj/main.o` with a warning.
- **Given** a build run from `/home/user/project` that compiles
  `src/main.c` to `obj/main.o` with `-I../include`, **when** `file` uses
  the absolute format, **then** `arguments` carry the source as
  `/home/user/project/src/main.c` and the output as
  `/home/user/project/obj/main.o`, and `-I../include` is unchanged. The
  source and output paths in `arguments` always use the format of
  `file`.
- The symlink-resolving format is rejected for input declared to come
  from another machine (`cli-input-from-another-machine`).

### Path remapping

A database recorded in one place (a container, a CI runner) names paths
that do not exist where it is used (the host, a checkout). A list of
remap rules in the configuration rewrites path prefixes so the entries
resolve there. Each rule has a prefix to replace and its replacement;
both are required. With no rules, no path changes.

- **Given** a rule from `/src` to `/home/me/p` and an entry with
  directory `/src/build` and file `/src/a.c`, **when** Bear writes the
  database, **then** the entry has directory `/home/me/p/build` and
  file `/home/me/p/a.c`.
- **Given** the same rule and an entry with directory `/opt/other`,
  **when** Bear writes the database, **then** the entry is unchanged.
- A rule matches whole path components: a rule from `/src` does not
  change `/srcx/a.c`.
- **Given** a rule whose replacement is relative, **when** Bear applies
  it, **then** the replacement starts from the directory set by
  [`cli-configuration-file`](cli-configuration-file.md) for relative
  paths, so a committed rule from `/src` to `.` means the project
  directory on every machine.
- Remapping runs after every stage that reads the file system: the
  source and tool filters, the missing-source check, and header
  entries see the paths before remapping
  ([`output-source-filter`](output-source-filter.md)). Duplicate
  detection runs after remapping, so an entry recorded at `/src/a.c`
  and an existing one at `/home/me/p/a.c` count as one file
  ([`output-duplicate-detection`](output-duplicate-detection.md)).
- **Given** a raw database captured in a container with paths under
  `/src`, a committed rule from `/src` to `.`, and the option for input
  from another machine, **when** rewrite mode reads it on the host,
  **then** every entry is kept with host paths, and they merge into an
  existing database when appending.
- **Given** remap rules, appending, a non-empty existing database, and
  a run without the option for input from another machine, **when**
  Bear starts, **then** it exits non-zero before any work starts. The
  diagnostic names the remap rules and points to overwriting the
  output, or to rewriting on the host with that option. A run whose
  existing database is missing or empty is not rejected.

- Remapping applies to the entry's directory, file, and output, and to
  the source and output paths inside the arguments.
- **Given** two rules whose prefixes both match a path, **when** Bear
  remaps it, **then** the rule with the longer prefix wins, whatever
  their order in the configuration.
- **Given** a rule whose prefix to replace is a relative path, **when**
  Bear loads the configuration, **then** it rejects it with an error
  that names the rule.

## Non-functional constraints

- The relative format handles paths that leave the directory, such as
  `../../other/dir/file.c`.

## Known limitations

- Paths inside other flags, such as include search paths (`-I`,
  `-isystem`, `--sysroot`), are neither transformed nor remapped. They are written as the build spelled them.
- With the `output` field off, an output path inside the arguments is
  not remapped, because Bear does not know which argument is the output.

## Rationale

- [No relative format for `directory`](../rationale/no-relative-directory-format.md)
- [Only invalid drops are reported at the end](../rationale/invalid-drops-reported-at-the-end.md)
- [Path remapping runs last](../rationale/path-remap-runs-last.md)
