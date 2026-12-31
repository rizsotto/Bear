<!-- Diataxis type: reference -->

# Configure Bear

To start a `bear.yml` file, run `bear config init > bear.yml`. It prints
every key as a comment, with its default or an example, and `schema: 5` as
the only live line. To convert a Bear 4 file, follow the [migration
guide](../guides/migrate-to-schema-5.md).

<!-- BEGIN GENERATED: scripts/generate-configuration-reference.py -- DO NOT EDIT. Edits inside this block are lost the next time the script runs. -->

Bear reads a YAML configuration file, found by search or named with
`--config`. Without one, built-in defaults apply. A key Bear does not
know is an error. The example below shows every section. See also
`bear config init` and `bear config show`.

```yaml
schema: 5
base: /home/me/project        # absolute only; default: the directory of the file
intercept:
  mode: wrapper               # default: preload on Linux and the BSDs
  socket:                     # not on Windows
    dir: /run/build           # default: see below
    access: owner             # default: owner, or all when run as root
recognize:
  - match: my-gcc.sh
    as: gcc
  - match: /opt/sdk/bin/cc
    as: clang
filter:
  tools:
    exclude: [nvcc]
  sources:
    include: [., ./tests/integration]   # default: none
    exclude: [./tests, "moc_*.cpp", "**/gen/*.c"]   # default: none
  duplicates: [directory, file]   # default
  missing_sources: drop           # default
entry:
  directory:
    path: canonical             # default: as-is
  file:
    path: canonical             # default: as-is
  arguments:
    write_as: arguments         # default
    from_response_files: true   # default: true, false with --no-local-lookups
    from_environment: true      # default
  output:
    include: true               # default
  paths:
    remap:                      # default: none
      - from: /src
        to: .
headers:
  from: siblings
```

The values are examples; the comments give the defaults. A JSON Schema
for editors is at
<https://rizsotto.github.io/Bear/reference/bear-schema-5.json>.

## schema

A file that is written at all must say `schema: 5`. Every other key is
optional.

## base

An absolute path. Relative paths and relative patterns in the file
(`filter.sources`) start from it. Default: the directory that holds the
file. A file found in the user configuration directory has no such start
directory, so it needs `base` when it holds a relative path or pattern;
else Bear stops with an error. Absolute paths, and patterns that start
with `**`, ignore it. `recognize` and `filter.tools.exclude` are not
joined: they match as the build wrote them.

## intercept

The interception method and its report socket.

- **`intercept.mode`**: `preload` or `wrapper`. Default: `preload` on Linux and the
  BSDs, `wrapper` on macOS and Windows.
- **`intercept.socket`**: Where the report socket lives and who may use it. Both
  methods report each execution to Bear over a UNIX domain socket, except
  on Windows, where Bear uses the loopback interface and this section is an
  error. Bear makes a directory named `bear-` followed by eight hex digits
  inside a base directory, puts the socket there, and removes both when it
  ends.
- **`intercept.socket.dir`**: The base directory. It must be an absolute path to a
  directory that exists. Default: the first of `XDG_RUNTIME_DIR`, `TMPDIR`
  and `/tmp` that is set and works. If none works, Bear reports over the
  loopback interface. A `socket.dir` turns that fallback off: when the
  socket cannot be made there, Bear does not run the build and exits with
  an error. `socket.access` alone keeps it.
- **`intercept.socket.access`**: `owner` or `all`. With `owner`, only the user who
  runs Bear can connect (the directory is mode 0700). With `all`, every
  user can (directory mode 0711, socket mode 0777), so a build step that
  runs as another user is still captured. With `all`, the base and every
  directory above it must let other users enter. A default base that does
  not is skipped, and a `socket.dir` that does not is an error. Default:
  `owner`, or `all` when Bear runs as root.

## recognize

Use this section when a compiler is not recognized, or is recognized
wrongly. The value is a list of items. Default: none.

- **`recognize.match`**: A path (has a `/`), a name (no `/`), or a name pattern (a
  name with a glob character: `*`, `?`, `[`). Required. A path need not
  exist on this machine, and cannot hold glob characters. A name matches
  the file name in any directory, so `my-gcc.sh` matches `my-gcc.sh`,
  `./my-gcc.sh` and `/any/dir/my-gcc.sh`; on Windows it also matches the
  name with a `.exe` suffix. A name pattern matches the file name the same
  way, so `xtensa-*-elf-gcc` matches `xtensa-esp32-elf-gcc`. A pattern that
  does not compile is an error. The same text may not appear twice. When
  items overlap, the most specific wins, in this order: a path (as written,
  then as resolved), a name, a name pattern, and last the bare file name of
  a path, for a build that spells only that name. Within one of these, the
  first item in the file wins.
- **`recognize.as`**: The compiler family. Required. The accepted values are the
  `as` names shown by `bear explain --compilers`. A launcher is not a
  valid value: launchers are recognized by their own name only.

Bear recognizes GCC- and Clang-compatible drivers (including
cross-compiler prefixed names), the common vendor compiler drivers and
standalone assemblers, `swiftc` and `valac`, compiler launchers, and MPI
compiler wrappers. `bear explain --compilers` lists every recognized
name with its `as` value.

Compiler launchers (`ccache`, `distcc`, `sccache`, `icecc`) are dropped
from the recorded command: `ccache gcc -c main.c` produces an entry for
`gcc -c main.c`.

MPI compiler wrappers are recorded as invoked, not expanded to the
compiler they wrap. Tooling that needs the wrapper's built-in include
paths can point at it directly, for example with clangd's
`--query-driver`.

C++20 module-interface units (`.cppm`, `.ixx`, and similar) are
recognized as sources. Precompiled `.pcm` files never appear as an
entry's `file`.

Sources are known by extension, unless the call names their language with
the compiler's own flag (`-x c`, `/Tc`, `/TC`): then the files it covers
are sources whatever their extension, so `cc -x c -c gen.inc` gets an
entry.

In wrapper mode Bear wraps a set of programs, and this section can only
add to it. The set is every compiler Bear recognizes by its built-in
names on `PATH` at startup, the programs named in the compiler
environment variables (`CC`, `CXX`, and similar), and the items of this
section that are paths (wrapped under their file name) or names (the
first program with that name on `PATH`). A name pattern adds nothing, so
a pattern that matches every name does not wrap the shell. An item that
does not exist is skipped. When two programs have the same file name, the
one named in a compiler environment variable wins, then a path item, then
a name item, then the `PATH` scan; Bear warns when an item you listed
loses. No item removes a program from the set. Preload mode intercepts
every executed program, whatever this section says.

The generic names `cc`, `c++`, and the HPE Cray PrgEnv wrapper `CC` are
classified by running the executable with `--version`. When that cannot
classify it, override it:

```yaml
recognize:
  - match: /usr/bin/cc
    as: clang
```

## filter

The rules that drop entries. A list that is not written drops nothing.
`duplicates` and `missing_sources` apply even without this section.

- **`filter.tools.exclude`**: A list of names, name patterns or paths. An entry
  whose tool matches one of them is dropped. The tool is the compiler as
  recorded, or the compiler after a launcher (`ccache nvcc -c k.cu` is
  `nvcc`). The syntax is that of `recognize.match`, with one difference: a
  path matches only that path, never another call of the same file name,
  and not the bare name. Default: none. The list also applies to entries
  read from an existing database when appending. A launcher (`ccache`,
  `distcc`, `sccache`, `icecc`), bare or as a path, is an error: list the
  compiler it runs instead. A masquerade path such as `/usr/lib/ccache/gcc` is valid,
  because its file name is a compiler, and it matches entries recorded with
  that path. This key does not change what gets wrapped.
- **`filter.sources.include`**, **`filter.sources.exclude`**: Lists of rules that keep or
  drop an entry by the path of its source file. A relative `file` is joined
  to the entry's `directory` first, and `.` and `..` are folded by text.
  Default: none. A rule is one of three forms:
  - A path (it has a `/`) names a file or a directory and matches it and
    everything below it, by whole components.
  - A pattern holds `*`, `?` or `[`; without a `/` it matches the base
    name, with a `/` it matches the full path or a parent directory. A `*`
    or `?` does not cross a `/`; a `**` component does.
  - A bare name (no `/`, no pattern character) matches a file or
    directory of that name at any depth, also in the directories above the
    project: `build` drops every file of a project checked out under
    `/build`. To mean one directory, write its path, such as `./build`.

  Paths decide first: of the path rules that contain the file, the deepest
  one decides, an include rule keeps it and an exclude rule drops it,
  whatever the order of the lists. A file no path rule contains is dropped
  when the include list is not empty, and kept otherwise. So
  `exclude: [./tests]` with `include: [./tests/integration]` keeps only
  the integration tests; write `include: [., ./tests/integration]` to keep
  the rest of the project too, or `/` in place of `.` to keep files
  outside the project as well.

  Patterns and bare names are allowed in the exclude list only. They run
  after the paths, drop a file the paths kept, and no include rule brings
  it back.

  Matching is case-sensitive on every platform and does not touch the file
  system: symlinks are not resolved. Paths are compared after
  `entry.directory.path` and `entry.file.path` formatting and before
  remapping.

  A relative path, and a relative pattern with a `/`, starts from the
  directory of the file, or from `base` (see base). `src/test` and
  `./src/test` mean the same.

  An empty item, a malformed pattern, a pattern or a name in the include
  list, or the same path in both lists is an error.
- **`filter.duplicates`**: A list of entry fields to compare (`file`, `arguments`,
  `directory`, `command`, `output`). Two entries are duplicates when all of
  the configured fields match; the first occurrence is kept. Default:
  `[directory, file]`. So one entry is kept per source file per directory,
  regardless of arguments; when a build compiles the same file with
  different flags, add `arguments` to keep an entry per configuration.
  `command` and `arguments` cannot both be listed, and the list cannot be
  empty.
- **`filter.missing_sources`**: `drop` or `keep`. Default: `drop`. With `drop`, an
  entry whose source file is missing from the file system is dropped. A
  relative `file` is checked against the entry's `directory`. A file that cannot be
  checked (for example, access to a parent directory is denied) counts as
  missing. The check runs when each entry is written, so in combined mode a
  file the build deletes after compiling it is usually kept, while in
  rewrite and parse mode it is dropped. Entries read when appending are
  checked the same way, so `bear -- true` trims entries for files that are
  gone. `--no-local-lookups` turns the check off, whatever this key says.

## entry

The shape of each entry.

- **`entry.directory.path`**, **`entry.file.path`**: How to format the path in these
  fields: `as-is` (no transformation), `canonical` (resolve symlinks;
  requires the path to exist), `absolute`, or `relative` (`file.path` only,
  relative to the `directory` field). Default: `as-is`. The `canonical`
  format is rejected with `--no-local-lookups`.
- **`entry.arguments.write_as`**: `arguments` writes the `arguments` array.
  `command` writes the `command` string, for consumers that read only that
  field. Default: `arguments`.
- **`entry.arguments.from_response_files`**: Replace `@file` response-file
  references with the file's tokenized contents (resolved relative to the
  compilation's working directory, expanded recursively, using the
  compiler's quoting convention). Default: `true`. With
  `--no-local-lookups` it is always off, and an explicit `true` is an
  error. When off, an `@file` argument is recorded verbatim. A missing or
  unreadable file is left literal with a warning. Some build tools delete
  the file once the compile is done (Ninja does), so a later
  `bear rewrite` run may find it gone.
- **`entry.arguments.from_environment`**: Fold compiler environment variables
  that act as implicit flags into the arguments. GCC/Clang header-search
  paths (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`,
  `OBJC_INCLUDE_PATH`) become include flags, and MSVC's `CL` / `_CL_`
  become leading / trailing options. Default: `true`. Set to `false` to
  record only the command-line flags.
- **`entry.output.include`**: Write the `output` field. Default: `true`.
- **`entry.paths.remap`**: A list of rules, each with `from` and `to`, both
  required. Default: none. A path under `from` moves under `to`, so a
  database recorded in a container resolves on the host.
  - The rule applies to `directory`, `file` and `output`, and to the
    source and output paths in the arguments. Paths in other flags, such as
    `-I`, `-isystem` and `--sysroot`, are not changed.
  - It matches whole path components (`/src` does not match `/srcx`), and
    when two rules match, the longer `from` wins, whatever their order.
  - `from` must be an absolute path. A relative `to` starts from the
    directory of the file, or from `base` (see base), so a committed rule
    from `/src` to `.` means the project directory on every machine.
  - Remapping runs after the filters, the `missing_sources` check and
    `headers`, which see the paths as the build wrote them, and before
    `duplicates`, so an entry for `/src/a.c` and an existing one for the
    remapped path count as one file.
  - With rules set, appending to a database that has entries is an error,
    unless `--no-local-lookups` is given. Use `--overwrite`, or capture
    without rules and run `bear rewrite --no-local-lookups` on the host.

## headers

When this section is written, Bear adds an entry for a header by cloning
the arguments of a compiled C/C++/Objective-C translation unit, with the
source path replaced by the header path and the output flag removed.
Default: no header entries. Rejected with `--no-local-lookups`.

- **`headers.from`**: Required. How headers are discovered and which translation
  unit donates the flags.
  - `siblings`: headers receive an entry cloned from a compiled source in
    the same directory. A symlink to a header gets an entry under the
    symlink's path. Zero prerequisites, but the flags are approximate, and
    headers in directories without compiled sources (the split `include/` +
    `src/` layout) get nothing.
  - `dependency-files`: reads the make-style `.d` dependency files the
    build already emitted (for example via `-MMD`) and adds an entry for
    each header prerequisite that resolves inside the compilation's working
    directory. Accurate, and reaches headers in other directories, but
    requires the build to have left dependency files on disk.

The header extension set is fixed (the built-in C-family headers). Header
entries pass `filter.duplicates` too, so by default a header with a real
entry gets no second one.


## One-off overrides

**`--set`** *KEY=VALUE* changes one key for one run, without editing the
file. Repeat it for more keys. *KEY* is the dotted path of the key, as in
`filter.sources.exclude`. It names a setting or a section, never a
position in a list. *VALUE* is YAML, so a list is written
`--set 'filter.duplicates=[file]'` and a mapping
`--set 'filter={missing_sources: keep}'`. A `--set` with no `=` or with
an empty key is a usage error.

The override applies on top of the one file Bear found, or the file named
with `--config`, or the built-in defaults when there is no file. Files are
never merged. Given twice for the same key, the last one wins.

- A list replaces the whole list in the file. A mapping replaces the whole
  section. Settings next to the key keep their values.
- An empty value or `null` removes the key, so the setting has its
  default and a list of rules is off: `--set filter.sources=null`.
- A relative path or pattern in an override starts from the directory Bear
  runs in, never from the directory of the file and never from `base`. To
  move the start for the file's own relative rules, set the base:
  `--set base=$PWD`. `base` must be absolute.

<!-- END GENERATED -->

## Where the file is found

Without `-c`/`--config`, Bear looks for `bear.yml` in the current
directory, then in each directory above it up to the file system root, then
in the user configuration directory: `$XDG_CONFIG_HOME` (or
`$HOME/.config`) on Unix, `%LOCALAPPDATA%` or `%APPDATA%` on Windows, and
the `Bear` directory inside each. Bear reads only the first file it finds.

## Editor completion

Editors that use
[yaml-language-server](https://github.com/redhat-developer/yaml-language-server)
can complete keys and mark errors in `bear.yml`. Put this on the first
line of the file:

```
# yaml-language-server: $schema=https://rizsotto.github.io/Bear/reference/bear-schema-5.json
```

The schema does not hold every rule. `bear config show` checks the file in
full.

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

See also: [Supported compilers](supported-compilers.md) for the values of
`recognize.as`, [Use Bear with ccache, distcc, or
icecc](../guides/recipes/ccache-distcc-icecc.md) for launchers, and the
[Recipes](../guides/recipes/index.md) for tasks that use these settings.
