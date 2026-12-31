<!-- Diataxis type: how-to -->

# Migrate a Bear 4 bear.yml to schema 5

Set `schema: 5`, rename the keys as in the table below, then run
`bear config show > /dev/null` to validate the file and `bear check` to
see what the new filters would drop.

Bear 5 rejects a schema 4 file (`"4.0"`, `"4.1"` or `"4.2"`). There is
no automatic conversion. Some rules also match differently, so a file
with renamed keys can give another database.

## Before and after

A `bear.yml` for Bear 4.3, kept in `/home/me/project`:

```yaml
schema: "4.2"
compilers:
  - path: /opt/sdk/bin/cc
    as: gcc
  - path: /usr/bin/nvcc
    ignore: true
sources:
  directories:
    - path: /home/me/project/tests
      action: exclude
    - path: /home/me/project/tests/integration
      action: include
  files:
    - pattern: "moc_*.cpp"
      action: exclude
duplicates:
  match_on: [file, arguments]
format:
  paths:
    directory: canonical
    file: canonical
  entries:
    include_output_field: false
headers:
  enabled: true
  strategy: siblings
```

The same settings for Bear 5:

```yaml
schema: 5
recognize:
  - match: /opt/sdk/bin/cc
    as: gcc
filter:
  tools:
    exclude: [nvcc]
  sources:
    include: [/, ./tests/integration]
    exclude: [./tests, "moc_*.cpp"]
  duplicates: [file, arguments]
entry:
  directory:
    path: canonical
  file:
    path: canonical
  output:
    include: false
headers:
  from: siblings
```

## Old and new keys

The defaults are those of Bear 4.3. The [configuration
reference](../reference/configuration.md) describes each new key.

| Bear 4 key | Bear 4.3 default | Schema 5 |
|---|---|---|
| `schema: "4.2"` | required | `schema: 5` |
| `intercept.mode` | per platform | `intercept.mode` |
| `intercept.socket.dir` | `XDG_RUNTIME_DIR`, `TMPDIR`, `/tmp` | `intercept.socket.dir` |
| `intercept.socket.access` | `owner`, or `all` as root | `intercept.socket.access`. On its own it no longer turns off the loopback fallback |
| `intercept.path`, `intercept.directory` (4.0 only) | none | remove |
| `compilers` | empty | `recognize`; an `ignore: true` item moves to `filter.tools.exclude` |
| `compilers[].path` | required, must exist | `recognize[].match`: a path, a name or a name pattern. Need not exist |
| `compilers[].as` | guessed from the file name, else `gcc` | `recognize[].as`, required |
| `compilers[].ignore` | `false` | `filter.tools.exclude` |
| `sources.only_existing_files` | `true` | `filter.missing_sources`: `drop` for `true`, `keep` for `false` |
| `sources.directories[].path` | none | an item of `filter.sources.include` or `filter.sources.exclude` |
| `sources.directories[].action` | required | the list that holds the item |
| `sources.files[].pattern` | none | an item of `filter.sources.exclude` |
| `sources.files[].action` | required | `exclude` only. An `include` pattern has no replacement |
| `duplicates.match_on` | `[directory, file]` (`[file, arguments]` in 4.0.0 to 4.0.2, `[directory, file, arguments]` in 4.0.3 to 4.1.4) | `filter.duplicates`. To keep one entry per set of flags, write `[directory, file, arguments]` |
| `format.paths.directory` | `as-is` | `entry.directory.path` |
| `format.paths.file` | `as-is` | `entry.file.path` |
| `format.entries.use_array_format` | `true` | `entry.arguments.write_as`: `arguments` for `true`, `command` for `false` |
| `format.entries.include_output_field` | `true` | `entry.output.include` |
| `format.arguments.from_response_files` | `true` (`false` in 4.1 and 4.2) | `entry.arguments.from_response_files` |
| `format.arguments.from_environment` | `true` | `entry.arguments.from_environment` |
| `headers.enabled` | `false` | write the `headers` section for `true`, leave it out for `false` |
| `headers.strategy` | `siblings` | `headers.from`, required |

## Source rules: the include trap

In Bear 4 a file that no rule matched was kept, and of the matching
rules in a list the last one won. In Bear 5 a non-empty
`filter.sources.include` drops every file outside it, and the deepest
path that contains a file decides. The order of the rules does not
matter.

Take "drop the tests, but keep the integration tests". This conversion
keeps only the integration tests, and drops `src/main.c` too:

```yaml
schema: 5
filter:
  sources:
    include: [./tests/integration]
    exclude: [./tests]
```

Add `/` to keep every other file, as Bear 4 did. Write `.` instead to
keep only the files under the project directory. On Windows `/` means
the drive that holds `bear.yml`:

```yaml
schema: 5
filter:
  sources:
    include: [/, ./tests/integration]
    exclude: [./tests]
```

A Bear 4 `include` rule with no `exclude` rule around it did nothing.
Remove it. If an `include` rule came before an `exclude` rule for a
parent directory, Bear 4 dropped the files. Bear 5 keeps them, so remove
that `include` rule too. If an `exclude` rule came before an `include`
rule for the same directory or a parent, Bear 4 kept the files. Remove
that `exclude` rule.

## Other changes to source rules

- A relative `file` in an entry is joined to the entry's `directory`
  before matching. Bear 4 compared the text of `file`, so an absolute
  rule missed `src/a.c`.
- A relative rule starts from the directory of `bear.yml`, or from
  [`base`](../reference/configuration.md#base). A file in the user
  configuration directory needs `base`, or absolute paths.
- A name without `/` matches at any depth: `build` drops `lib/build/c.c`
  as well, and every file of a project under `/build`. Write `./build`
  for one directory. The `include` list takes
  paths only, so write `./src`, not `src`.
- `*` and `?` in a pattern no longer cross a `/`. Use `**` for any
  number of directories.
- A pattern with a `/` is relative to the same directory as a path.
  Write `**/gen/**/*.c` where Bear 4 took `*/gen/*.c`.
- A source file that Bear cannot check, for example in a directory with
  no access, counts as missing. Bear 4 kept it. Bear 4.0 to 4.2 did
  not check for missing files at all.

## Compiler settings

- `as` is required, and takes a family name from [Supported
  compilers](../reference/supported-compilers.md). Aliases that Bear 4.0
  and 4.1 took, such as `gnu` or `llvm`, are errors.
- Remove an item whose `as` is `wrapper` or a launcher such as `ccache`.
  Bear 4.0 to 4.2 took these.
- `ignore: true` dropped every compiler with the file name of its `path`.
  A path in `filter.tools.exclude` matches that path only. Write the name
  (`nvcc`) to keep the old meaning.
- In wrapper mode, one `compilers` item without `ignore` made Bear wrap
  only the listed compilers. A `recognize` item only adds to what Bear
  wraps. To drop a compiler's entries, use `filter.tools.exclude`.

## Unknown keys and where the file is found

Bear 4 ignored a key it did not know. Bear 5 stops with an error that
names it, so remove stale and misspelled keys.

Bear 5 also looks for `bear.yml` in the parent directories. See [where
the file is
found](../reference/configuration.md#where-the-file-is-found).

## Change the command line

| Bear 4 | Bear 5 |
|---|---|
| `bear semantic` | `bear rewrite` |
| `bear parse-sh` | `bear parse sh` |
| `bear semantic --print-compilers` | `bear explain --compilers` |
| every command that writes a database replaced it, unless given `--append` | every one appends to it, unless given `--overwrite` |
| `bear --append -- make` | `bear -- make` (`--append` is still accepted) |

Every command that writes a database now appends to one that exists:
`bear -- make`, `bear rewrite` and `bear parse`. An old entry stays until
a run with `--overwrite`, unless its source file is gone, a filter drops
it, or a new entry takes its place. Two cases do not append: output to
stdout, and `bear rewrite` when the output is also an input.

A script that needs a fresh database adds `--overwrite`:

```sh
bear --overwrite -- make
bear rewrite --overwrite -i events.json
```

Bear 4.3 accepts that option too. In Bear 4.0 and 4.1, `bear semantic` read
`events.json` by default: name it with `bear rewrite -i events.json`.
`bear intercept` wrote `events.json` by default there: name it with
`bear intercept -o events.json -- make`.
See [Command-line options](../reference/command-line.md).

## Check the result

Validate the file. No output means Bear can use it:

```sh
bear config show > /dev/null
```

Then run the new rules over a database that Bear 4 wrote:

```sh
bear check -i compile_commands.json
```

Nothing is written. Each warning names an entry that `bear rewrite` would
drop, change or add, and the exit status is 3 when there is one. Entries
of compilers that Bear does not recognize are different: one warning
gives their count, and they do not change the exit status. Name the
compiler in `recognize` to keep them. An entry that the old rules already
dropped is not in that database, so it cannot show up.
