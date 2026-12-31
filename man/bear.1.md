% BEAR(1) Bear User Manuals
% László Nagy
% December 11, 2026
<!-- to generate the final `bear.1` file, run `pandoc -s -t man bear.1.md -o bear.1` -->

# NAME

bear - generate a compilation database for Clang tooling

# SYNOPSIS

**bear** [*OPTIONS*] \-\- *BUILD_COMMAND*...

**bear intercept** [*OPTIONS*] \-\-output *FILE* \-\- *BUILD_COMMAND*...

**bear rewrite** [*OPTIONS*]

**bear parse sh** [*OPTIONS*]

**bear parse strace** [*OPTIONS*]

**bear check** [*OPTIONS*]

**bear explain** [*OPTIONS*] [\-\- *COMMAND*...]

**bear config init**

**bear config show** [*OPTIONS*]


# DESCRIPTION

Bear produces a JSON compilation database (`compile_commands.json`).
Clang-based tools such as clangd and clang-tidy read this file to learn
how each source file of a project is compiled: with which compiler,
which flags, from which directory. Bear recovers this from the build
itself.

Bear works in two stages. First it captures the commands as a stream of
execution events, from a real build run or from the log of one. Then it
recognizes the compiler invocations among those events, parses their
command lines, and writes the compilation database.

## Modes

**Combined mode** (default)
: `bear -- <build command>` runs the build and writes the database. The
result is exact, so use this mode whenever you can run the build.

**Intercept mode**
: `bear intercept` runs the build and writes the captured events to a
file, without analyzing them.

**Rewrite mode**
: `bear rewrite` runs no build. It reads an event stream or an existing
compilation database, from any tool, and writes a compilation database.

**Check mode**
: `bear check` runs no build and writes nothing. It reports whether
`bear rewrite` would change a compilation database, so it works as a
gate in CI.

**Explain mode**
: `bear explain` runs no build and writes no database. It shows how Bear
reads each execution of an input, so you can find out why a file is
missing from the database, or why an entry has its flags.

**Parse mode**
: `bear parse` runs no build. It writes the database from a log of the
commands a build ran. It is less exact than interception, so use it when
the build cannot be run.

## Interception methods

The `intercept.mode` configuration key selects one of two methods (see
CONFIGURATION for the default on each platform). **Preload** injects a
small library into every process the build starts and observes its
`exec()` calls. It is transparent to the build, but it cannot observe
statically linked executables. It is unavailable on Windows, and on
macOS while System Integrity Protection is enabled; forcing it there is
an error. **Wrapper** substitutes the known compilers with Bear's
wrapper executable. It works on every platform, but the build has to
pick the wrapper up: a "configure" step that discovers compilers must
itself run under Bear (see TROUBLESHOOTING).

# OPTIONS

**-c, \-\-config** *FILE*
: Path of the configuration file (see CONFIGURATION). May be given before
or after a subcommand, once.

**\-\-set** *KEY=VALUE*
: Override one configuration key for this run (see One-off overrides
under CONFIGURATION). May be repeated, and may be given before or after
a subcommand.

**-o, \-\-output** *FILE*
: Path of the compilation database to write (default:
`compile_commands.json`). `-` is not accepted here, because standard
output belongs to the build. To stream the database, use
`bear rewrite --output -`.

**-a, \-\-append**
: Merge into an existing output file. This is the default. New entries go
first, so with the default `filter.duplicates` a rebuilt file replaces
its old entry. Old entries stay until their source file is gone (see
`filter.missing_sources`), a filter drops them, or a run uses
`--overwrite`. So a file removed from the build but not from disk keeps
its entry, and a second build directory gives two entries per file.

**\-\-overwrite**
: Replace the output file with only this run's entries. The old file is
not read. Not accepted together with `--append`.

**-h, \-\-help**
: Print help.

**-V, \-\-version**
: Print version.


# COMMANDS

## bear intercept

Use it to run an expensive build once and process its events several
times, for example with different configurations.

**bear intercept** [*OPTIONS*] \-\-output *FILE* \-\- *BUILD_COMMAND*...

**-o, \-\-output** *FILE*
: Path of the event file to write. Required, and `-` is not accepted: the
build owns standard output.

## bear rewrite

`bear rewrite` is a plain filter: diagnostics go to standard error, and
both ends can be standard streams.

**bear rewrite** [*OPTIONS*]

**-i, \-\-input** *FILE*
: Path of the event file or compilation database to read (default: `-`,
standard input). Bear tells the kinds apart by the content, never by the
file name: an input whose first non-blank character is `[` is a
compilation database, an input that is a run of JSON objects each
followed by a comma is a run of `-MJ` fragments, and any other input is
an event stream.

: Bear reads each entry of a database as the compiler call it records,
run in its `directory`, with no environment, and treats it like an
intercepted call: a launcher is dropped, the `recognize` hints apply,
the flags are parsed, and the entry is rebuilt in the configured form. A
`command` is split as POSIX shell words, or with the Windows
command-line rules when Bear runs on Windows. A relative `directory` is
taken against the folder that holds the input file, or the current
directory for standard input, and the resolved directory is written.
Flags the producer's compiler took from the environment do not show up.

: An entry whose compiler Bear does not recognize is dropped. Bear prints
one warning with the count, and `RUST_LOG=info` lists each one. To keep
such an entry, name the compiler in a `recognize` item: the entry is then
parsed as that family. An entry with both `arguments` and `command`, or
with neither, is invalid.

: A database with some invalid entries is read without them, with a
warning that counts them. A database that is not valid JSON is read up
to the break, with a warning.

: Fragments are what Clang's `-MJ` option writes, one file per compiled
source. Concatenate them and pipe them in, for example
`find build -name '*.o.json' -exec cat {} + | bear rewrite`. Each
object is read as an entry of a database, with every rule above, and the
comma after the last one is fine. An empty fragment file adds nothing. A
run in which an object has no comma after it, or in which fragments mix
with event lines, is an input error.

: Give `-i` more than once to merge several inputs into one database.
Databases and event files mix, and `-` may be given once. Bear reads the
inputs in the order given. When two inputs hold the same file,
`filter.duplicates` decides which entry survives: with the default
match, the earlier input's. When any input cannot be read, Bear writes
nothing, and the previous output is unchanged.

: When the output file is also an input (`-i compile_commands.json` with
the default output), Bear rewrites it in place and does not merge the
existing output: an entry the rewrite drops is gone.

**-o, \-\-output** *FILE*
: Path of the compilation database to write (default:
`compile_commands.json`). `-` writes to standard output. That write is
not atomic, and `--append` is rejected with it.

**-a, \-\-append**
: As in combined mode. It is the default for a file, not for
`--output -`.

**\-\-overwrite**
: As in combined mode.

**\-\-no\-local\-lookups**
: The input comes from another machine. Bear does not check that sources
exist: the missing-source filter is off, whatever
`filter.missing_sources` says, also for entries already in the output
file.

: Bear does not run a compiler to identify it. A `cc`, `c++`, or `CC`
with no configured family is parsed as Clang. Clang's flag table
includes GCC's, so a GCC call is read the same, except for a rare GCC
argument such as `-load` or a `-lazy...` library flag. Configure the
compiler's family in `recognize` to avoid this. A configured compiler
path matches only by the path as written, or by its file name when the
build invoked the compiler by that bare name. Bear resolves no path on
this machine.

: The settings that read this machine's files are errors:
`entry.directory.path: canonical`, `entry.file.path: canonical`, a
`headers` section, and `entry.arguments.from_response_files: true`. A
configuration file found automatically applies as usual, so if it has
one of these settings, pass `--config` with another file.

## bear check

Uses the configuration as `bear rewrite` does.

**bear check** [*OPTIONS*]

**-i**, **\-\-input** *FILE*
: A compilation database to check (default: `compile_commands.json` in
the current directory). Repeat it to check several. An event file is a
usage error (exit status 2).

**\-\-no-local-lookups**
: The input comes from another machine, as in rewrite mode. The checks
that need this machine's files give no findings.

**-c**, **\-\-config** *FILE*, **\-\-set** *KEY=VALUE*
: The configuration, as in rewrite mode.

A finding is an entry that a rewrite would drop, change, or add. Each is
one warning line on standard error, and standard output stays empty:

    bear: warning: src/old.c: dropped by filter.missing_sources (source gone)
    bear: warning: src/a.c: dropped by filter.duplicates (same directory, file)
    bear: warning: src/b.c: launcher 'ccache' would be dropped
    bear: warning: src/c.c: dropped by filter.sources.exclude "/p/src/vendor"
    bear: warning: src/d.c: file would be written as /p/src/d.c
    bear: warning: src/e.h: header entry would be added
    bear: warning: src/f.c: dropped (the call compiles nothing)
    bear: 7 problems in 1288 entries; fix with: bear rewrite -i compile_commands.json

The last line gives the command that fixes them. For one database it
rewrites that database in place. For several databases it reads the same
ones. It carries the options that change the result (**-c**,
**\-\-set**, **\-\-no-local-lookups**).

A change of shape only is not a finding: a `command` that would be
written as `arguments`, an `output` field that would be added, or flags
that would come from response files.

Entries of unrecognized compilers are findings too, and share one
warning:

    bear: warning: 2 entries of unrecognized compilers would be dropped; name one in recognize to keep it
    bear: 2 problems in 2 entries; fix with: a recognize item for the compiler

A run without findings does not mean that the database is complete. Bear
checks the entries that are there, not the compiler calls that never
became one.

## bear explain

The input is read as in rewrite mode. Each execution is read in the
context the input recorded: its working directory, its environment, and
its `PATH`. That context decides which compiler `cc` is, the flags that
come from the environment, relative sources and response files.

**bear explain** [*OPTIONS*] [\-\- *COMMAND*...]

For a bug report, intercept the build, pick the executions with `jq`, and
explain them:

    bear intercept -o events.json -- make
    jq -c 'select(.arguments | index("src/a.c"))' events.json | bear explain

**-i, \-\-input** *FILE*
: Path of an event file or compilation database to read (default: `-`,
standard input). Not accepted together with a command.

**\-\-json**
: Print JSON: one array with an object per execution. Its shape is not
stable yet: field names and nesting may change. The text form is for
people and may change between releases.

**\-\-compilers**
: Print the compilers and launchers Bear recognizes, with a description
and, for each compiler, the family name (`as`) a configuration uses to
select it, then exit. Not accepted with `--config`, `--set`, an input,
`--json`, `--no-local-lookups` or a command.

**\-\-no\-local\-lookups**
: As in rewrite mode: no program runs to identify a compiler (an
ambiguous name such as `cc` is read as Clang unless a `recognize` item
names its family). A command given after `\-\-` still uses Bear's own
environment.

**\-\- *COMMAND*...**
: Explain one command, in the current directory and with Bear's own
environment, instead of reading an input. That is not the build's
context, so for a bug report use recorded events.

Each execution gets one block, in input order. A block holds:

- the program, and how Bear recognized it: the family, and whether a
  `recognize` item matched (it names the item), the `--version` probe
  identified it (for a bare name, on the `PATH` of this run, not the
  build's), or the name alone did. A program that is not a compiler
  says so.
- the launcher Bear dropped, if any.
- the passes the call runs.
- each argument with its role, the passes it affects, and where it came
  from: the command line, a response file, or an environment variable.
  A source shows the passes that run on it.
- the entries the call gives, or the rule that drops each one, worded as
  `dropped by` *key* `"`*value*`"`, with the configuration key and the
  item of its list that matched.
- the stages that did not run.

Only the stages that judge one execution on its own take part in the
outcome: `filter.tools.exclude`, `filter.sources` and the check that an
entry is valid. Duplicate detection, the missing-source check and merging
into an existing database do not apply. The configuration applies as in
rewrite mode.

## bear parse

The log format is a required word, and Bear never guesses it:

`sh`
: Shell command text, such as the output of `make -n`.

`strace`
: The log of `strace -f`, recorded on Linux.

A missing or unknown format is a usage error (exit status 2). A log read
under the wrong format gives skip warnings or an empty database.

**bear parse** *FORMAT* [*OPTIONS*]

## bear parse sh

Parses shell command text. Typical input is a build system's dry-run
output, or a saved build log:

    make -n | bear parse sh

**bear parse sh** [*OPTIONS*]

**-i, \-\-input** *FILE*
: Path of the shell text to parse (default: `-`, standard input).

**-o, \-\-output** *FILE*, **-a, \-\-append**, **\-\-overwrite**
: As in rewrite mode.

**-C, \-\-directory** *DIR*
: Initial working directory for the parsed commands (default: the
directory Bear runs in). Use it for input captured elsewhere (a CI log, a
dry run from another checkout). Give an absolute path.

**\-\-no\-local\-lookups**
: As in rewrite mode. In addition, Bear's own environment is not used:
only a `VAR=value` word in front of a command applies to that command.

The configuration applies as in combined mode.

`parse sh` understands a subset of POSIX shell syntax: word splitting and
quoting; the `;`, `&&`, `||`, `&`, and `|` separators; comments;
redirections; `cd`, `pushd` and `popd`; brace groups (`{ ...; }`, whose
`cd` persists past the closing brace); simple variables (`NAME=value`,
then `$NAME` or `${NAME}`, when the value is known for sure); and make's
`Entering directory` / `Leaving directory` markers, which track the
working directory across a recursive build. Sub-makes print these markers
by default; run `make -nw` to have the top-level make print them too, so
the log itself names the build root.

Anything outside that subset is skipped and reported on standard error
with its line number and reason. This covers subshells, command
substitution, a `$NAME` with no known value, other parameter expansion,
globs in the executable position, here-documents, unterminated quotes,
function definitions, and shell keywords such as `if` or `for`. A skip
covers the command it is in, or the rest of its line. A subshell or an
unterminated quote skips the whole line. A command before the skip on the
same line still counts. When a `cd` cannot be followed (`cd $X`, a bare
`cd`), the working directory is unknown, and commands are skipped until
an absolute `cd` or a make marker sets it again.

The result is approximate:

- A dry run can omit commands. A sub-make called as `make`, not
  `$(MAKE)`, does not run, so its commands never print. Compiles whose
  source list comes from `$(shell ...)` or `$(wildcard ...)` over files
  not built yet never print.
- Silent rules, custom launchers and response files hide details.
- A `cd` or `pushd` inside a skipped line is not seen, so later entries
  can have the wrong directory.
- `popd` with nothing saved goes to the start directory.
- Variables hold for the whole input, up to 1024 names. A later name
  counts as unknown.
- Bare executable names are resolved with the environment and `PATH` of
  the parse run, not of the build.
- Only POSIX `sh` text is supported.

The output filters still see this machine's file system. With the default
`filter.missing_sources: drop`, a log whose sources are absent gives an
empty database.

For a log from a CI runner, a container, or a colleague's machine, pass
`--no-local-lookups`. Commands before the first directory change in the
log, and every command of a log without directory changes, run in the
initial working directory. Pass `-C` with the directory as it was on the
other machine, or those entries carry the directory Bear runs in. `-C` is
taken as written and is not checked. Write source filter rules and
compiler paths in the configuration as the paths appear in the log.

## bear parse strace

Use it for the builds that interception cannot see: statically linked
tools, setuid programs, and builds that scrub the environment. The log is
recorded on Linux, and Bear reads it on every host. Record the build like
this:

    strace -f -v -s 65535 -y -o build.log \
      -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork \
      make
    bear parse strace -i build.log

**bear parse strace** [*OPTIONS*]

The options are those of `bear parse sh`: `-i`, `-o`, `-a`,
`--overwrite`, `-C`, `--no-local-lookups`, `-c` and `--set`. Here `-C` is
the directory of the first process, which the log does not hold.

Each successful `execve` or `execveat` call is one execution, with
strace's escapes decoded. A failed call (`make` searching `PATH`) and the
lines of other system calls, signals and exits give nothing, without a
warning.

Bear follows the working directory of each process through the `clone`,
`clone3`, `fork`, `vfork`, `chdir` and `fchdir` lines. Record with `-y`,
or a `fchdir` leaves the directory unknown.

Record with `-v`, so the log holds the environment of each exec, and
environment-derived flags such as `CPATH` work as in every mode. Without
`-v` each exec has an empty environment, and Bear prints one warning.
Bear's own environment is never used.

strace shortens long strings and lists unless `-s` is large. An exec
whose program path or arguments strace shortened (shown with `...`) is
skipped with a warning. A shortened environment variable is not used, but
its exec stays; Bear warns when the variable matters to the build, such
as `CPATH`. A line that is not strace output, an unfinished call that
never resumed, and an exec in a process of unknown directory are skipped
with a warning too. The run fails when the log is not empty and every
exec record was skipped or none was present.

An exec that strace did not follow, or a log cut short, gives no entry.

## bear config init

Prints a starter configuration file on standard output and exits. Save it
with a redirect:

    bear config init > bear.yml

**bear config init**

Only `schema: 5` is set. Every other key is a comment: the settings at
their defaults, and the lists of rules as examples. Saved as is, the file
means the built-in defaults. `--config` and `--set` are usage errors
here.

## bear config show

Prints the configuration Bear would use for a run, as YAML, and exits.
Bear reads the output back as the same configuration.

**bear config show** [**\-\-config** *FILE*] [**\-\-set** *KEY=VALUE*]...

Comments in the output name the configuration file and how Bear found it,
and the start directory of relative paths. `# default` marks a setting
the file leaves out, and `# --set` marks one that an override set. A list
of rules or a section that is off shows as one comment line, such as
`# tools: none`. Relative source rules print as Bear uses them, so they
show as absolute paths.

`bear config show > /dev/null` checks a file without a build. Do not
redirect the output onto the file Bear reads: the shell empties that file
first.


# OUTPUT

Bear writes a JSON compilation database conforming to the Clang JSON
Compilation Database specification (see SEE ALSO): a JSON array of entry
objects with the following fields.

**directory**
: The working directory of the compilation.

**file**
: The main translation unit source file.

**arguments**
: The compilation command as an array of strings (the default).

**command**
: The compilation command as a single string, quoted with POSIX
shell rules, or the Windows command-line rules on Windows (written
instead of `arguments` when `entry.arguments.write_as` is
`command`).

**output**
: The file produced by the compilation (optional).

By default Bear does not transform paths: each entry records them as
they appeared in the intercepted invocation, so `file` and `output` are
often relative to `directory`. Use `entry.directory.path` and
`entry.file.path` in the configuration to normalize them.

Two compilers produce an entry shape worth knowing about:

- **swiftc**: a whole-module invocation naming several `.swift` sources
produces one entry per source, each with all the arguments of the
invocation. The repetition is expected. The internal `swift-frontend`
jobs that `swiftc` spawns give no entries.
- **valac**: one entry per `valac` invocation (valac compiles all of a
target's `.vala`/`.gs` sources together as one unit); the entry's `file`
is the first source and every source is kept in the command. Since valac
transpiles to C and compiles the result, the database also contains
entries for the generated C files (see TROUBLESHOOTING for the clangd
consequences).


# CONFIGURATION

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

- **mode**: `preload` or `wrapper`. Default: `preload` on Linux and the
BSDs, `wrapper` on macOS and Windows.
- **socket**: Where the report socket lives and who may use it. Both
methods report each execution to Bear over a UNIX domain socket, except
on Windows, where Bear uses the loopback interface and this section is an
error. Bear makes a directory named `bear-` followed by eight hex digits
inside a base directory, puts the socket there, and removes both when it
ends.
- **socket.dir**: The base directory. It must be an absolute path to a
directory that exists. Default: the first of `XDG_RUNTIME_DIR`, `TMPDIR`
and `/tmp` that is set and works. If none works, Bear reports over the
loopback interface. A `socket.dir` turns that fallback off: when the
socket cannot be made there, Bear does not run the build and exits with
an error. `socket.access` alone keeps it.
- **socket.access**: `owner` or `all`. With `owner`, only the user who
runs Bear can connect (the directory is mode 0700). With `all`, every
user can (directory mode 0711, socket mode 0777), so a build step that
runs as another user is still captured. With `all`, the base and every
directory above it must let other users enter. A default base that does
not is skipped, and a `socket.dir` that does not is an error. Default:
`owner`, or `all` when Bear runs as root.

## recognize

Use this section when a compiler is not recognized, or is recognized
wrongly. The value is a list of items. Default: none.

- **match**: A path (has a `/`), a name (no `/`), or a name pattern (a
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
- **as**: The compiler family. Required. The accepted values are the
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

- **tools.exclude**: A list of names, name patterns or paths. An entry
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
- **sources.include**, **sources.exclude**: Lists of rules that keep or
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
- **duplicates**: A list of entry fields to compare (`file`, `arguments`,
`directory`, `command`, `output`). Two entries are duplicates when all of
the configured fields match; the first occurrence is kept. Default:
`[directory, file]`. So one entry is kept per source file per directory,
regardless of arguments; when a build compiles the same file with
different flags, add `arguments` to keep an entry per configuration.
`command` and `arguments` cannot both be listed, and the list cannot be
empty.
- **missing_sources**: `drop` or `keep`. Default: `drop`. With `drop`, an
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

- **directory.path**, **file.path**: How to format the path in these
fields: `as-is` (no transformation), `canonical` (resolve symlinks;
requires the path to exist), `absolute`, or `relative` (`file.path` only,
relative to the `directory` field). Default: `as-is`. The `canonical`
format is rejected with `--no-local-lookups`.
- **arguments.write_as**: `arguments` writes the `arguments` array.
`command` writes the `command` string, for consumers that read only that
field. Default: `arguments`.
- **arguments.from_response_files**: Replace `@file` response-file
references with the file's tokenized contents (resolved relative to the
compilation's working directory, expanded recursively, using the
compiler's quoting convention). Default: `true`. With
`--no-local-lookups` it is always off, and an explicit `true` is an
error. When off, an `@file` argument is recorded verbatim. A missing or
unreadable file is left literal with a warning. Some build tools delete
the file once the compile is done (Ninja does), so a later
`bear rewrite` run may find it gone.
- **arguments.from_environment**: Fold compiler environment variables
that act as implicit flags into the arguments. GCC/Clang header-search
paths (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`,
`OBJC_INCLUDE_PATH`) become include flags, and MSVC's `CL` / `_CL_`
become leading / trailing options. Default: `true`. Set to `false` to
record only the command-line flags.
- **output.include**: Write the `output` field. Default: `true`.
- **paths.remap**: A list of rules, each with `from` and `to`, both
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

- **from**: Required. How headers are discovered and which translation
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

**\-\-set** *KEY=VALUE* changes one key for one run, without editing the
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

# EXIT STATUS

In combined and intercept mode, Bear ends the way the build ended. When
the build exits on its own, Bear exits with the same code: 0 when the
build succeeds, the same non-zero code when it fails. When the build
handles a signal and exits on its own, Bear exits with the build's code,
0 included. On Windows Bear exits with the build's full exit code.

On Unix, when a signal kills the build, Bear ends by the same signal, with
core dumps turned off for Bear. A shell shows the same signal name as for
the build alone, without "(core dumped)". When a signal reaches Bear and
no build is running, Bear ends by that signal on Unix and exits with
`0xC000013A` on Windows.

If Bear exits 0, it published the output. An empty database does not
change the exit status of a build, a rewrite or a parse: Bear prints one
warning that says why it is empty.

`bear config init` exits 0 once it has printed the starter file.
`bear config show` exits 0 once it has printed the configuration, and
non-zero, with nothing on standard output, when the configuration cannot
be used.

In rewrite mode, Bear exits 0 on success and non-zero when the analysis
fails. It exits non-zero when every non-empty line of an event stream is
rejected, and when a compilation database holds entries but no valid
one, or breaks before its first entry. A database with at least one
valid entry gives 0, even when no entry is written, and so does a
database that is an empty JSON array, with a warning.

In check mode, Bear exits 0 when a rewrite would leave the inputs alone
and 3 when it would change or drop at least one entry. An error of Bear's
own exits 1, and so do inputs that hold no entry. A malformed command
line exits 2.

In explain mode, Bear exits 0 when it could read the input, whatever
the outcome of each execution, and non-zero when it cannot read it.

In parse mode, Bear exits 0 when the input could be parsed - even
when the database comes out empty because the text named no compiler
invocations - and also on empty input (with a warning on standard
error). It exits non-zero when every non-empty input line was skipped.

If Bear itself encounters an internal error, it exits non-zero
regardless of the build command's status.

# SIGNALS

Bear stands in for the build. The build runs in Bear's process group and
session, so the terminal treats Bear and the build as one job. Ctrl-C,
Ctrl-Z, terminal input and closing the terminal work as they do without
Bear. A signal that was ignored when Bear started stays ignored for the
build, except `SIGPIPE` and `SIGCHLD`, which the build always starts with
at their default action. `bear-wrapper` follows the same rules.

While the build runs, a termination signal belongs to the build. Bear
passes `SIGHUP`, `SIGINT`, `SIGQUIT` and `SIGTERM` on to the process it
started, unless the terminal already gave the signal to that process.
Bear sends no signal of its own and waits for the build as long as it
takes. It does not stop the other processes of the build, and it does not
force a build that ignores signals to stop. On Windows only Ctrl-C and
`SIGTERM` are seen, and Bear waits for the build.

While no build runs, a signal aborts Bear. This covers rewrite mode,
explain mode, parse mode, and the time Bear writes the output. Bear prints
a warning, removes its temporary files, leaves an output file as it was,
and ends by the signal. Entries already written to standard output stay
written.

If a signal reaches Bear while the build runs, the build was interrupted.
When appending, which is the default, and the build does not exit 0,
nothing is written: an existing output stays as it was, and a missing one
is not created. With `--overwrite`, the captured entries replace the
output. In intercept mode, the event file holds the events captured so
far. When the interrupted build does not exit 0, Bear prints one warning
that says what happened to the output. A build that exits 0 always
publishes and prints no warning. A build killed by a signal that did not
go through Bear is a failed build, and a failed build publishes.


# ENVIRONMENT

**XDG_RUNTIME_DIR**, **TMPDIR**
: Where Bear puts its report socket: see `intercept.socket` under
CONFIGURATION.

**RUST_LOG**
: Selects the diagnostic format and verbosity on standard error. When
unset, Bear uses the UNIX style, `bear: message` (and `wrapper:` or
`preload:` from its helper processes), showing warnings and errors only.
When set to a level (`error`, `warn`, `info`, or `debug`, in increasing
verbosity), Bear switches to a developer format that tags every line with
a timestamp, the level, the emitting process and its pid, and the source
location.


# FILES

The configuration file `bear.yml` is searched in the following
locations, in order; the first file found is loaded:

**`./bear.yml`**
: The current working directory.

**`../bear.yml`**, and so on up to the file system root
: Each parent directory, nearest first.

**`$XDG_CONFIG_HOME/bear.yml`**, **`$XDG_CONFIG_HOME/Bear/bear.yml`** (Unix)
: When `$XDG_CONFIG_HOME` is set.

**`$HOME/.config/bear.yml`**, **`$HOME/.config/Bear/bear.yml`** (Unix)
: When `$XDG_CONFIG_HOME` is unset.

**`%LOCALAPPDATA%\bear.yml`**, **`%LOCALAPPDATA%\Bear\bear.yml`** (Windows)
: When `%LOCALAPPDATA%` is set.

**`%APPDATA%\bear.yml`**, **`%APPDATA%\Bear\bear.yml`** (Windows)
: When `%APPDATA%` is set.

A file found by search that is not valid YAML, or does not match the
configuration format, is an error. Bear does not skip it for the next
location.


# EXAMPLES

Generate a database for a Make project:

    bear -- make

For a CMake project in preload mode, only the build needs Bear:

    cmake -B build
    bear -- cmake --build build

In wrapper mode the configure step must also run under Bear, so it
discovers the wrapper as the compiler. `--overwrite` on the build drops
the entries of the configure run:

    bear -- cmake -B build
    bear --overwrite -- cmake --build build

Capture once, analyze many times:

    bear intercept --output events.json -- make
    bear rewrite --input events.json
    bear --config strict.yml rewrite --input events.json --output strict.json

Move a database captured in a container to the host. In the container,
capture without remapping:

    bear --output raw.json -- make

On the host, a committed `bear.yml` maps the container path to the
project directory (`.` is the directory of the file):

```yaml
schema: 5
entry:
  paths:
    remap:
      - from: /src
        to: .
```

Then rewrite without looking up files, which are not here:

    bear rewrite --no-local-lookups -i raw.json -o compile_commands.json

Apply Bear's filters and header entries to a database that CMake
wrote, without building:

    bear --set headers.from=siblings rewrite -i build/compile_commands.json

Clean a database in place. The existing output is not merged in:

    bear rewrite -i compile_commands.json

Merge the databases of several build directories:

    bear rewrite -i core/build/compile_commands.json \
                 -i plugins/build/compile_commands.json

Start a configuration file:

    bear config init > bear.yml

See what a run would use, or check a file without a build:

    bear config show
    bear --set 'filter.duplicates=[file]' config show
    bear config show > /dev/null

Recover a database from a dry run, without building:

    make -n | bear parse sh

For a recursive Make build, add `-w`, so the log names the top
directory too:

    make -nw | bear parse sh

Update the database after rebuilding one part of the project:

    bear -- make -C src/module

Drop the entries of a tool Bear should not list, with a `bear.yml`:

```yaml
schema: 5
filter:
  tools:
    exclude: [nvcc]
```

Synthesize entries for headers in a split `include/` + `src/` layout,
when the build emits `.d` dependency files:

```yaml
schema: 5
headers:
  from: dependency-files
```


# TROUBLESHOOTING

## Debug logging

Before reporting any issue, run Bear with debug logging enabled and
include the output in the report:

    RUST_LOG=debug bear -- <build command>

## Empty output

Bear ends the run with one warning that says why:

    bear: warning: Compilation database is empty: the build ran no compiler that Bear recognizes

The most common cause is an incremental build with everything up to
date: it runs no compiler. Run a clean build.

In wrapper mode, a "configure" step that detects compilers records the
real compiler path before Bear can substitute the wrapper. Run the
configure step under Bear too, then run the build with `--overwrite` (see
EXAMPLES).

## Compiler variables with flags

In wrapper mode Bear accepts the GNU Make convention of a compiler
variable carrying a trailing flag or two (`CC="gcc -std=c11" make`): it
splits the value on whitespace, resolves the first token as the
compiler, and rewrites the variable so the build still sees the flags.
Native Windows build systems (MSBuild, `nmake`) do not read `CC`/`CXX`
from the environment. For anything beyond simple whitespace-separated
tokens (quoting, metacharacters, substitutions), use `CFLAGS` /
`CXXFLAGS` / `LDFLAGS` instead; Bear passes those through untouched.

## Preload errors in cross-compilation

An error like `version 'GLIBC_2.33' not found (required by
.../libexec.so)` means Bear's preload library was built against a newer
glibc than the one the SDK's compilers load: the library must be
ABI-compatible with the libc of the intercepted process, not only with
the host's. Use a Bear build linked against a glibc no newer than the
SDK's. The documentation site has commands to compare the two versions.

## Language servers on Vala projects

vala-language-server reads the `command` field and ignores the
`arguments` array; build the database with
`entry.arguments.write_as: command`. In a mixed C/Vala project,
clangd also indexes the `valac` entries and emits unknown-argument
noise on them; suppress it with a `.clangd` file:

```yaml
If:
  PathMatch: .*\.vala
Diagnostics:
  Suppress: '*'
```

## Getting help

Consult the documentation site for known problems and search existing
issues before opening a new report. Follow the bug report template, and
always include the `RUST_LOG=debug` output.


# SEE ALSO

**clangd**(1), **clang-tidy**(1), **make**(1)

Documentation site, with task pages for build systems, platforms, and
toolchains: <https://rizsotto.github.io/Bear/>

The Clang JSON Compilation Database specification:
<https://clang.llvm.org/docs/JSONCompilationDatabase.html>

Project homepage and issue tracker:
<https://github.com/rizsotto/Bear>

# COPYRIGHT

Copyright (C) 2012-2026 by László Nagy
<https://github.com/rizsotto/Bear>
