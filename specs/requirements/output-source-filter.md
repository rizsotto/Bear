---
title: Source filtering by path, name and pattern
status: implemented
---

## Intent

Users often want to keep some sources out of the database. Files under
`/usr/include`, generated files such as Qt `moc` output or protobuf
stubs, vendored trees such as `third_party`, or test-only sources in
`src/test/` clutter it and may confuse tools like clangd or clang-tidy.
Two lists, one that includes and one that excludes, let the user keep
or drop entries by the path of their source file. Paths decide first;
name patterns and bare names in the exclude list then drop matching
sources wherever they sit. The order of the items in a list never
matters. Both lists are off by default.

## Acceptance criteria

Path rules:

- **Given** no rules, **when** Bear writes the database, **then** every
  entry is kept, whatever its path.
- **Given** an exclude rule for `/usr/include` and no include rules,
  **when** a build compiles `/p/src/main.c` and a file under
  `/usr/include`, **then** only `/p/src/main.c` is written. With no
  include rules, a file no path rule contains is kept.
- **Given** include rules for `/p/src` and `/p/src/test/integration`
  and an exclude rule for `/p/src/test`, **when** a build compiles
  `/p/src/main.c`, `/p/src/test/unit.c` and
  `/p/src/test/integration/api.c`, **then** `main.c` and `api.c` are
  kept and `unit.c` is dropped. Of the path rules that contain the
  file, the deepest one decides: an include rule keeps it, an exclude
  rule drops it.
- **Given** the same rules written in any other order, **when** the
  same build runs, **then** the result is the same.
- **Given** an include rule for `/p/src` only, **when** a build
  compiles `/p/lib/external.c`, **then** it is dropped. When there is
  at least one include rule, a file no path rule contains is dropped.
  Bear adds no path of its own to the include list.
- **Given** an exclude rule for `/p/tests` and an include rule for
  `/p/tests/integration`, **when** a build compiles `/p/src/main.c`,
  **then** it is dropped, because the include list is not empty and no
  rule contains it.
- **Given** a rule for `/p/src`, **when** a build compiles
  `/p/src/main.c` and `/p/srcx/main.c`, **then** only `/p/src/main.c`
  matches. A path rule matches whole path components, never part of a
  name. It matches the file it names, and every file in that directory
  and its subdirectories.
- **Given** an exclude rule for the file `/p/src/main.c`, **when** a
  build compiles `/p/src/main.c` and `/p/src/main.cpp`, **then**
  `main.c` is dropped and `main.cpp` is kept.

Patterns and bare names:

- **Given** events that compile `main.cpp` and `moc_window.cpp`, and an
  exclude pattern `moc_*.cpp`, **when** Bear runs, **then** the database
  holds `main.cpp` only.
- **Given** events that compile `/p/src/main.cpp` and
  `/p/generated/main.cpp`, and an exclude pattern `/p/generated/*.cpp`,
  **when** Bear runs, **then** the database holds `/p/src/main.cpp`
  only. A pattern holds `*`, `?` or `[`. A pattern without a path
  separator matches the base name. A pattern with one matches the full
  source path or one of its parent directories.
- **Given** events that compile `/p/third_party/zlib/inflate.c` and
  `/p/src/main.c`, and the bare name `third_party` in the exclude list,
  **when** Bear runs, **then** the database holds `/p/src/main.c` only.
  A bare name has no path separator and no pattern character. It
  matches a file or directory of that name at any depth.
- **Given** events that compile `/p/src/main.cpp` and
  `/p/src/moc_window.cpp`, an include rule for `/p/src`, and an exclude
  pattern `moc_*.cpp`, **when** Bear runs, **then** the database holds
  `/p/src/main.cpp` only. Patterns and bare names apply after the path
  rules have kept a file, and a match drops it. No rule brings it back,
  not even a deeper include path.

Every rule:

- **Given** an entry with `directory` `/p/build` and `file`
  `../src/a.c`, **when** the rules are applied, **then** a rule for
  `/p/src` contains it. A relative `file` is joined to the entry's
  `directory` first, and `.` and `..` are folded by text alone. A rule
  matches the same source whether the entry's `file` is relative or
  absolute.
- **Given** an exclude rule for `/p/src`, **when** a build compiles
  `/p/src/main.c`, `/p/Src/main.c` and `/p/SRC/main.c`, **then** only
  `/p/src/main.c` is dropped. Matching is case-sensitive on every
  platform, Windows and macOS included.
- **Given** an existing database and a run that is appending, **when**
  Bear writes the database, **then** the existing entries pass the
  rules the same way as new ones.
- **Given** an entry that stands for a whole invocation as one
  translation unit (`output-compilation-entries`), **when** the rules
  are applied, **then** the entry is kept or dropped as a unit, by the
  one source in its `file` field.
- Paths are compared after path formatting (`output-path-format`) and
  before any path remapping.

Relative rules:

- **Given** a configuration file `/p/bear.yml` with an exclude rule
  `./src/test` and an exclude pattern `gen/*.c`, **when** Bear runs in
  `/p/build` and a build compiles `/p/src/test/u.c` and `/p/gen/x.c`,
  **then** both are dropped. A relative rule starts from the directory
  that holds the file (`cli-configuration-file`).
- **Given** the rules `src/test` and `./src/test`, **when** Bear applies
  them, **then** they mean the same.

Rules Bear rejects when it loads the configuration:

- **Given** a rule with an empty path, **when** Bear loads the
  configuration, **then** loading fails with an error.
- **Given** the same path in the include and the exclude list, **when**
  Bear loads the configuration, **then** loading fails with an error
  that names the path.
- **Given** a pattern or a bare name in the include list, **when** Bear
  loads the configuration, **then** loading fails with an error that
  names the rule.
- **Given** a malformed pattern, **when** Bear loads the configuration,
  **then** loading fails with an error that names the rule.

## Non-functional constraints

- Matching does not touch the file system: no stat calls, no symlink
  resolution.

## Known limitations

- Symlinks are not resolved. A rule for `/real/path` does not match a
  file reached through `/symlink/path`. The symlink-resolving path
  format (`output-path-format`) resolves paths before matching.
- For a one-unit invocation whose sources span an included and an
  excluded directory, only the source in `file` counts. Real builds do
  not produce such input, so the gap has no test.

## Rationale

- [One home per setting: the CLI and configuration design](../rationale/cli-and-config-design.md)
- [Source filter: the deepest path wins](../rationale/source-filter-deepest-path-wins.md)
- [Generated-file filtering uses user-supplied globs](../rationale/generated-file-filter-globs.md)
