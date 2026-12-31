<!-- Diataxis type: reference -->

# Configure Bear

Bear reads an optional `bear.yml`. Every key is optional except `schema`,
which is required once you write a file at all; every section below
states its default, so a key you do not write keeps that value. The
canonical source for every key, accepted value, and default is the
[`bear(1)` man page][manpage] CONFIGURATION section.

To start a file, run `bear config init > bear.yml`. It prints every key as
a comment, with its default or an example, and `schema: 5` as the only live
line. To see what Bear would use, run `bear config show`.

## Where the file is found

Without `--config`, Bear searches for `bear.yml` in the current working
directory first, then in each directory above it up to the file system
root, nearest first. Run from a subdirectory of your project, Bear finds
the file at the project root. If none is found, it looks in the
platform's per-user configuration directory
(the XDG locations on Linux and the BSDs, `%LOCALAPPDATA%` /
`%APPDATA%` on Windows). The first file found is loaded; the rest are
not consulted. The exhaustive, ordered list of paths is the man page's
FILES section. Pass `-c`/`--config FILE` to load a specific file
instead of searching.

## schema

```yaml
schema: 5
```

Names the configuration format version this file is written for. It is
the one key with no default: a file that omits it, or names a version
this Bear release does not read, is rejected rather than partially
applied. A file with a schema 4 version (`"4.2"`) is rejected with a
message that points to the [migration
guide](../guides/migrate-to-schema-5.md). A key Bear does not know is
an error too: the message names the file and the full key, and suggests
the closest known key when one is close.

## base

```yaml
base: /home/me/project
```

An absolute path. Relative paths and patterns in the file
(`filter.sources`) start from it. Without it they start from the
directory that holds the file, whether you named the file with
`--config` or Bear found it. A file in the user configuration directory
belongs to no project, so it needs `base` when it holds a relative path
or pattern. Without it Bear stops before any work and names the file and
the setting. Absolute paths, and patterns that start with `**`, ignore
`base`. `recognize` and `filter.tools.exclude` are not joined: they
match as the build wrote them.

## intercept

```yaml
intercept:
  mode: wrapper
```

- **`intercept.mode`**: `preload` or `wrapper`. Default: `preload` on
  Linux and the BSDs, `wrapper` on macOS and Windows.

```yaml
intercept:
  socket:
    dir: /run/build
    access: all
```

- **`intercept.socket.dir`**: the directory in which Bear makes its
  report socket. An absolute path to a directory that exists. Default:
  the first of `XDG_RUNTIME_DIR`, `TMPDIR` and `/tmp` that is set and
  works.
- **`intercept.socket.access`**: `owner` or `all`. `all` lets a build
  step that runs as another user report. Default: `owner`, or `all` when
  Bear runs as root.

On Windows the section is a configuration error. Only `socket.dir`
turns off the fallback to the loopback interface. The man page has the
directory permission rules.

## recognize

```yaml
recognize:
  - match: my-gcc.sh
    as: gcc
  - match: /opt/sdk/bin/cc
    as: clang
```

Default: no items (every compiler is recognized automatically).

- **`recognize.match`**: a path (has a `/`), a name (no `/`), or a name
  pattern (a name with a glob character: `*`, `?`, `[`). Required. A
  path need not exist on this machine, and cannot hold glob characters.
  A name matches the file name in any directory, so `my-gcc.sh` matches
  `my-gcc.sh`, `./my-gcc.sh` and `/any/dir/my-gcc.sh`. On Windows it also
  matches the name with a `.exe` suffix. A name pattern matches the file
  name the same way, so `xtensa-*-elf-gcc` matches
  `xtensa-esp32-elf-gcc`. A pattern that does not compile is an error.
  The same text may not appear twice. When items overlap, the most
  specific wins, in this order: a path (as written, then as resolved), a
  name, a name pattern, and last the bare file name of a path, for a
  build that spells only that name. Within one of these, the first item
  in the file wins.
- **`recognize.as`**: the compiler family. Required. The accepted values
  are the family ids listed on [Supported
  compilers](supported-compilers.md), which is generated from Bear's own
  compiler definitions. `bear explain --compilers` prints the same
  set for the version you have installed. A launcher (`ccache`, `distcc`,
  `sccache`, `icecc`) is not a valid value, and Bear refuses the item.
  Launchers are recognized by their own name only, so do not list a
  renamed one (see [Use Bear with ccache, distcc, or
  icecc](../guides/recipes/ccache-distcc-icecc.md)).

In wrapper mode Bear wraps every compiler it recognizes by its built-in
names on `PATH` at startup, and the programs named in the compiler
environment variables (`CC`, `CXX`, and similar). The items of this
section only add to that set. A path item is wrapped under its file name.
A name item wraps the first program with that name on `PATH`. A name
pattern adds nothing, so a pattern that matches every name does not wrap
the shell. An item that does not exist is skipped. When two programs have
the same file name, the one in a compiler environment variable wins, and
Bear warns when an item you listed loses. Preload mode is unaffected,
because it intercepts every executed program regardless of this section.

## filter

```yaml
filter:
  tools:
    exclude: [nvcc]
  duplicates: [directory, file]
  missing_sources: drop
```

A list a filter does not name drops nothing. `duplicates` and
`missing_sources` are not lists of patterns, so they carry defaults: a
file with no `filter` section still drops entries whose source is
missing and duplicate entries.

- **`filter.tools.exclude`**: names, name patterns or paths of tools. An
  entry whose tool matches one of them is dropped. The tool is the
  compiler as recorded, or the compiler after a launcher: `ccache nvcc -c
  k.cu` is `nvcc`. The syntax is the one of `recognize.match`, with one
  difference: a path matches only that path, never another call of the
  same file name, and not the bare name. A name or a name pattern matches
  the file name in any directory. The list also applies to entries read
  from an existing database when appending. An item that is a launcher
  (`ccache`, `distcc`, `sccache`, `icecc`), bare or as a path, is an
  error: list the compiler it runs instead. A masquerade path such as
  `/usr/lib/ccache/gcc` is valid, and matches entries recorded with that
  path. Excluding a tool does not change what Bear wraps. Default: none.
- **`filter.sources.include`**, **`filter.sources.exclude`**: rules that
  keep or drop an entry by the path of its source file. A rule is one of
  three forms:
  - A path (has a `/`), such as `/usr/include`. It matches that file or
    directory and everything below it, by whole components: `/p/src`
    does not match `/p/srcx/a.c`.
  - A pattern (holds `*`, `?` or `[`), such as `moc_*.cpp` or
    `/p/generated/*.cpp`. Without a `/` it matches the base name. With a
    `/` it matches the full path or a parent directory. A `*` does not
    cross a `/`; a `**` component does, as in `**/gen/*.c`.
  - A bare name (no `/`), such as `third_party`. It matches a file or
    directory of that name at any depth, also in the directories above
    the project: `build` drops every file of a project checked out
    under `/build`. To mean one directory, write its path, such as `./build`.

  Paths decide first. Of the path rules that contain the file, the
  deepest one decides: an include rule keeps it, an exclude rule drops
  it. The order of the items does not matter. A file no path rule
  contains is dropped when the include list is not empty, and kept
  otherwise. Patterns and bare names go in the exclude list only. They
  run after the paths and drop a file the paths kept; a deeper include
  does not bring it back. Matching is case-sensitive on every platform.
  It works on the path text: a relative `file` is joined to the entry's
  `directory` and `.` and `..` are folded, and symlinks are not
  resolved. A relative path, or a relative pattern with a `/`, starts from
  the directory of the file, or from `base`; `src/test` and `./src/test`
  mean the same. Default: none.

  A non-empty include list drops every file outside it. To drop the tests
  but keep the integration tests and the rest of the project, list the
  project directory, `.`, too. Files outside the project are still
  dropped. Write `/` instead of `.` to keep them:

  ```yaml
  schema: 5
  filter:
    sources:
      include: [., ./tests/integration]
      exclude: [./tests]
  ```

- **`filter.duplicates`**: list of entry fields to compare: `file`,
  `arguments`, `directory`, `command`, `output`. Two entries are
  duplicates when all configured fields match; the first occurrence is
  kept. Default: `[directory, file]`.
- **`filter.missing_sources`**: `drop` or `keep`. With `drop`, an entry
  whose source file is missing is dropped. Entries read from the
  existing database when appending are checked too. The
  `--no-local-lookups` option of `rewrite` and `parse sh` turns it off.
  The man page says when the check runs and which files count as
  missing. Default: `drop`.

## entry

```yaml
entry:
  directory:
    path: canonical
  file:
    path: canonical
  arguments:
    write_as: arguments
    from_response_files: true
    from_environment: true
  output:
    include: true
  paths:
    remap:
      - from: /src
        to: .
```

### entry.directory and entry.file

- **`entry.directory.path`**: `as-is`, `absolute`, or `canonical`.
  Default: `as-is`. `canonical` is rejected with `--no-local-lookups`.
- **`entry.file.path`**: `as-is`, `absolute`, `canonical`, or
  `relative` (relative to the `directory` field). Default: `as-is`.
  `canonical` is rejected with `--no-local-lookups`.

### entry.arguments

- **`entry.arguments.write_as`**: `arguments` writes the
  `arguments` array, `command` writes the `command` string. Default:
  `arguments`.
- **`entry.arguments.from_response_files`**: expand `@file`
  response-file references into their tokenized contents. Default:
  `true`. With `--no-local-lookups` it is always off, and an explicit
  `true` is an error. A missing file stays as the `@file` argument, with
  a warning. Some build tools delete the file once the compile is done
  (Ninja does), so a later `bear rewrite` run may find it gone.
- **`entry.arguments.from_environment`**: fold compiler
  environment variables (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`,
  `OBJC_INCLUDE_PATH`, MSVC's `CL` / `_CL_`) into the recorded arguments.
  Default: `true`.

### entry.output

- **`entry.output.include`**: include the `output` field. Default:
  `true`.

### entry.paths

- **`entry.paths.remap`**: a list of `{from, to}` rules, both required.
  A path under `from` moves under `to`, so a database recorded in a
  container resolves on the host. Default: no rules, no change.
  - The rule applies to `directory`, `file` and `output`, and to the
    source and output paths in the arguments. Paths in other flags
    (`-I`, `-isystem`, `--sysroot`) stay as the build wrote them.
  - It matches whole path components: `/src` does not match `/srcx`.
    When two rules match, the longer `from` wins.
  - `from` must be an absolute path. A relative `to` starts from the
    directory of the file, or from `base`, so `{from: /src, to: .}` means
    the project directory on every machine. In `--set` it starts from the
    directory Bear runs in.
  - Remapping runs after the filters, the `missing_sources` check and
    `headers`, which see the paths as the build wrote them. It runs
    before `duplicates`.
  - It needs no file on this machine, so `--no-local-lookups` accepts it.
    Without that option, a run that appends to a database that has
    entries is an error: use `--overwrite`, or capture without rules and
    run `bear rewrite --no-local-lookups` on the host.

## headers

```yaml
headers:
  from: dependency-files
```

Leave the section out and there are no header entries. Write it and
header-entry synthesis is on. Rejected with `--no-local-lookups`.

- **`headers.from`**: `siblings` or `dependency-files`. Required. An
  empty `headers` section is an error that lists both choices.

## Editor completion

Editors that use
[yaml-language-server](https://github.com/redhat-developer/yaml-language-server)
can complete keys and mark errors in `bear.yml`. Put this on the first
line of the file:

```
# yaml-language-server: $schema=https://rizsotto.github.io/Bear/reference/bear-schema-5.json
```

The [schema](bear-schema-5.json) does not hold every rule. `bear config
show` checks the file in full.

## One-off overrides

`--set KEY=VALUE` changes one key for one run, without editing the file.
`KEY` is a dotted path such as `filter.sources.exclude`. `VALUE` is YAML.
Repeat the flag for more keys. It works before or after a subcommand.

```sh
bear --set 'filter.duplicates=[file]' --set filter.missing_sources=keep -- make
```

- The override applies on top of the file Bear found, the file named with
  `--config`, or the defaults when there is no file. Files are never
  merged. For the same key the last override wins.
- A list replaces the whole list in the file, and a mapping replaces the
  whole section. Settings next to the key keep their values.
- An empty value or `null` removes the key, so the setting has its default
  and a list of rules is off: `--set filter.sources=null`.
- A relative path in an override starts from the directory Bear runs in,
  not from the file and not from `base`. `--set base=$PWD` moves the start
  for the file's own relative rules. `base` must be absolute.
- An error about an override names it (`--set filter.sourcez`), and an
  unknown key gets the same suggestion as in a file. A key never names a
  position in a list.

## Checking what is actually in effect

`bear config show` prints the configuration Bear would use for a run, as
YAML, and runs no build:

```sh
bear config show
bear --set 'filter.duplicates=[file]' config show
```

The first line names the file and how Bear found it. A trailing `# default`
marks a setting the file leaves out, and `# --set` marks one that an
override changed. A list of rules that is off shows as one comment line,
such as `# tools: none` or `# paths: none`. Relative source rules and
remap replacements show as absolute paths, and
a comment names the directory they start from.

A file Bear cannot use gives a non-zero exit status and empty standard
output, so `bear config show > /dev/null` checks a file in CI. Do not
redirect the output onto the file Bear reads: the shell empties that file
first.

See also: [How Bear works](../understanding/how-it-works.md) for the interception and
semantic-analysis mechanism this configuration shapes, [Supported
compilers](supported-compilers.md) for compiler recognition, and the
[Recipes](../guides/recipes/index.md) for task-oriented uses of these sections
(for example excluding generated sources).

  [manpage]: https://github.com/rizsotto/Bear/blob/master/man/bear.1.md
