<!-- Diataxis type: reference -->

# Command-line options

`bear` runs in these modes, selected by the subcommand or its absence:
combined (`bear`, no subcommand, the default), `bear intercept`, `bear
rewrite`, `bear explain`, and `bear parse`. Options given before `--`
belong to Bear; everything after `--` is the build command, passed
through untouched.

- **Combined** runs the build, captures it, and writes the compilation
  database in one step. It is the default and the recommended way to run
  Bear.
- **`bear intercept`** runs the build and only captures it, writing the
  raw event stream to a file for later analysis.
- **`bear rewrite`** reads an event stream or a compilation database and
  writes the compilation database, without running a build. `bear
  semantic` is its older name. It is kept for a few releases, takes the
  same options, and prints no warning. `bear semantic --print-compilers`
  does what `bear explain --compilers` does.
- **`bear explain`** shows how Bear reads each execution of an input.
- **`bear parse FORMAT`** writes the compilation database from a log of
  the commands a build ran, without running anything. The format word is
  required. `sh` reads shell command text, such as a build's dry-run
  output or a saved build log. `strace` reads the log of `strace -f`.
  `bear parse-sh` is the older name of
  `bear parse sh`. It is kept for a few releases, takes the same
  options, and prints no warning.

`bear config init` is not a run mode. It prints a starter `bear.yml` to
standard output and does nothing else. Save it with `bear config init >
bear.yml`.

See [How Bear works](../understanding/how-it-works.md) for the mechanism
behind capture and analysis, [Configure Bear](configuration.md) for every
key the `-c`/`--config` file accepts, and [Exit status](exit-status.md)
for what Bear's own exit code means in each mode.

<!-- BEGIN GENERATED: scripts/generate-command-line-reference.py -- DO NOT EDIT. Edits inside this block are lost the next time the script runs. -->

## Global usage

```
bear [OPTIONS] -- <BUILD_COMMAND>...
bear [OPTIONS] <COMMAND>
```

Bear is a tool that generates a compilation database for clang tooling.

### Subcommands

| Command | Description |
|---|---|
| `intercept` | intercepts command execution |
| `rewrite` | run Bear's pipeline on events or a compilation database |
| `semantic` | older name of rewrite, kept as an alias |
| `check` | report what a rewrite would change in a compilation database |
| `explain` | show how Bear reads each execution of an input, and what happens to it |
| `config` | Print a starter bear.yml, or the effective configuration |
| `parse` | build a database from a log of the commands a build ran |
| `parse-sh` | older name of parse sh, kept as an alias |
| `help` | Print this message or the help of the given subcommand(s) |

### Arguments

| Argument | Description |
|---|---|
| `<BUILD_COMMAND>...` | Build command |

### Options

| Flag | Description | Default |
|---|---|---|
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `-h, --help` | Print help | - |
| `-V, --version` | Print version | - |

## bear intercept

intercepts command execution

```
bear intercept [OPTIONS] --output <FILE> -- <BUILD_COMMAND>...
```

### Arguments

| Argument | Description |
|---|---|
| `<BUILD_COMMAND>...` | Build command |

### Options

| Flag | Description | Default |
|---|---|---|
| `-o, --output <FILE>` | Path of the event file to write | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

## bear rewrite

run Bear's pipeline on events or a compilation database

```
bear rewrite [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of a compilation database or event file to read; repeat to merge several | `-` |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

Reads a compilation database, or the event stream that `bear intercept` writes, and produces the compilation database. The input kind is told from its content, not its name, e.g.:

```sh
bear rewrite -i build/compile_commands.json
```

## bear semantic

older name of rewrite, kept as an alias

```
bear semantic [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of a compilation database or event file to read; repeat to merge several | `-` |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `--print-compilers` | Print the compilers Bear recognizes and exit | - |
| `-h, --help` | Print help | - |

The older name of `bear rewrite`, kept for a few releases. It takes the same options and gives the same result. `--print-compilers` does what `bear explain --compilers` does, e.g.:

```sh
bear semantic --input events.json
```

## bear check

report what a rewrite would change in a compilation database

```
bear check [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of a compilation database to check; repeat to check several | `compile_commands.json` |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

Writes nothing. Prints a warning for each entry that `bear rewrite` would drop or change, then the command that fixes them, and exits 3 when there is any, e.g.:

```sh
bear check -i compile_commands.json
```

## bear explain

show how Bear reads each execution of an input, and what happens to it

```
bear explain [OPTIONS] [-- <BUILD_COMMAND>...]
```

### Arguments

| Argument | Description |
|---|---|
| `[BUILD_COMMAND]...` | Command to explain, run in the current directory and environment |

### Options

| Flag | Description | Default |
|---|---|---|
| `--compilers` | Print the compilers Bear recognizes and exit | - |
| `-i, --input <FILE>` | Path of an event file or compilation database to read | `-` |
| `--json` | Print JSON (the shape is not stable yet) | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

Reads the event stream that `bear intercept` writes, or a compilation database, and explains each execution: the compiler, its arguments, and the entries it gives or the rule that drops them, e.g.:

```sh
bear explain -i events.json
bear explain -- gcc -c a.c
```

## bear parse

build a database from a log of the commands a build ran

```
bear parse <FORMAT> [OPTIONS]
```

Formats:

```sh
sh      shell text: make -n, a build log
strace  strace -f output (Linux)
help    Print this message or the help of the given subcommand(s)
```

Options:

```sh
-h, --help  Print help
```

## bear parse sh

shell text: make -n, a build log

```
bear parse sh [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of the shell text to parse | `-` |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `-C, --directory <DIR>` | Initial working directory for the parsed commands | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

Parses the text a build system prints in dry-run mode and writes the compilation database, without running a build, e.g.:

```sh
make -n | bear parse sh
```

## bear parse strace

strace -f output (Linux)

```
bear parse strace [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of the strace log to parse | `-` |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `-C, --directory <DIR>` | Initial working directory for the parsed commands | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

Reads the log of `strace -f` and writes the compilation database, without running a build. Record the build with:

```sh
strace -f -v -s 65535 -y -o build.log -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork COMMAND
```

```sh
bear parse strace -i build.log
```

## bear parse-sh

older name of parse sh, kept as an alias

```
bear parse-sh [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-i, --input <FILE>` | Path of the shell text to parse | `-` |
| `-o, --output <FILE>` | Path of the result file | `compile_commands.json` |
| `-a, --append` | Merge into the existing output file (the default) | - |
| `--overwrite` | Replace the existing output file instead of merging into it | - |
| `-C, --directory <DIR>` | Initial working directory for the parsed commands | - |
| `--no-local-lookups` | Input comes from another machine: do not look up files, programs, or environment on this machine | - |
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

The older name of `bear parse sh`, kept for a few releases. It takes the same options and gives the same result, e.g.:

```sh
make -n | bear parse-sh
```

## bear config

Print a starter bear.yml, or the effective configuration

```
bear config <COMMAND>
```

### Subcommands

| Command | Description |
|---|---|
| `init` | Print a starter bear.yml |
| `show` | Print the effective configuration |
| `help` | Print this message or the help of the given subcommand(s) |

### Options

| Flag | Description | Default |
|---|---|---|
| `-h, --help` | Print help | - |

## bear config init

Print a starter bear.yml

```
bear config init
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-h, --help` | Print help | - |

## bear config show

Print the effective configuration

```
bear config show [OPTIONS]
```

### Options

| Flag | Description | Default |
|---|---|---|
| `-c, --config <FILE>` | Path of the config file | - |
| `--set <KEY=VALUE>` | Override a configuration key | - |
| `-h, --help` | Print help | - |

<!-- END GENERATED -->
