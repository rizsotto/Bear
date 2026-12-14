---
title: Dropping the entries of named tools
status: implemented
---

## Intent

Some builds run a compiler whose entries the user does not want, such
as `nvcc` for CUDA sources that the editor cannot read. A list of tools
to exclude drops every entry of those tools. It removes entries; it
never changes one. It is off by default.

## Acceptance criteria

- **Given** no tool exclude list, **when** Bear writes the database,
  **then** no entry is dropped for its tool.
- **Given** a tool exclude list with `nvcc`, **when** a build runs
  `gcc -c a.c` and `/usr/local/cuda/bin/nvcc -c k.cu`, **then** the
  database holds the entry for `a.c` only.
- **Given** the same list, **when** a build runs
  `ccache nvcc -c k.cu`, **then** no entry for `k.cu` is written. The
  tool is the entry's compiler after the launcher is dropped
  (`recognition-compiler-launchers`).
- An item in the list is matched as a recognition hint is matched: a
  name, a name pattern, or a path. That matching is owned by
  `recognition-compiler-names`, and so is the load error for a path
  with a pattern character.
- **Given** a tool exclude list with a path, **when** a build runs a
  tool with the same file name from another path, or by its bare name,
  **then** that entry is kept. A path matches only that path.
- **Given** a tool exclude list with an item whose file name is a
  launcher name (any name Bear recognizes as a launcher,
  `recognition-compiler-launchers`), as a bare name such as `ccache` or
  as a path such as `/usr/bin/ccache`, **when** Bear loads the
  configuration, **then** it exits non-zero before any work starts,
  and the diagnostic says the item is a launcher and to list the
  compiler instead.
- **Given** a tool exclude list with a masquerade path, whose file name
  is a compiler, such as `/usr/lib/ccache/gcc`, **when** Bear loads
  the configuration, **then** it is accepted, and entries recorded
  with that path are dropped.
- **Given** a tool exclude list with a path that does not exist on this
  machine, **when** Bear loads the configuration, **then** it is
  accepted.
- **Given** an existing database with an entry of an excluded tool,
  and a run that is appending, **when** Bear writes the database,
  **then** that entry is dropped. Existing entries pass the list the
  same way as new ones.
- **Given** an excluded tool, **when** Bear runs the build, **then**
  excluding it does not change which programs Bear intercepts. Only its
  entries are dropped.
- There is no list that keeps only the named tools.
- An entry is written only when every filter accepts it; the
  composition is owned by `output-missing-source-filter`.

## Rationale

- [One home per setting: the CLI and configuration design](../rationale/cli-and-config-design.md)
