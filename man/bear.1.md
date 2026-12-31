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
which flags, from which directory. Build systems know this, but most do
not export it; Bear recovers it from the build itself.

Bear works in two stages. First it captures the commands a build
executes, and writes them as a stream of execution events. The capture
either observes a real build run, or parses the text of a dry run. Then
semantic analysis recognizes the compiler invocations among those
events, parses their command lines, and writes the compilation
database.

## Modes

**Combined mode** (default)
: `bear -- <build command>` runs the build, captures and analyzes in one
step, and writes the database. This is the recommended way to use Bear:
it observes the commands the build actually executes, so the result is
exact. Use it whenever you can run the build.

**Intercept mode**
: `bear intercept` runs the build but only captures, writing the raw
event stream to a file. Useful when the build is expensive and you want
to run it once and process the events several times, for example to
try different output configurations.

**Rewrite mode**
: `bear rewrite` runs no build: it is a filter that reads an event
stream (from `bear intercept`, or any producer of the documented event
format), or a compilation database (from CMake, Ninja, Meson, or Bear
itself), and writes the compilation database. Combine it with intercept
mode to re-generate the database without rebuilding.

**Check mode**
: `bear check` runs no build and writes nothing. It asks one question of
one or several compilation databases: would `bear rewrite` change them?
It exits 0 when a rewrite would leave them alone and 3 when it would
not, so it works as a gate in CI.

**Explain mode**
: `bear explain` runs no build and writes no database. It reads the
same input as rewrite mode and shows, for each execution, how Bear read
it and what happened to it. Use it to find out why a file is missing
from the database, or why an entry has the flags it has.

**Parse mode**
: `bear parse` produces the compilation database from a log of the
commands a build ran, without executing anything. The log format is a
required word after `parse`; Bear never guesses it. The formats are
`sh`, shell command text, and `strace`, the log of a traced build.
Typical input for `sh` is a build system's dry
run (`make -n`) or a saved build log. It is a text parser and inherently
lower fidelity than interception; reach for it when the build cannot be
run, for example to recover a database from a CI log. See its
limitations under COMMANDS.

## Interception methods

Interception itself has two methods, selectable in the configuration
file. **Preload** (the default on Linux and the BSDs) injects a small
library into every process the build starts and observes its `exec()`
calls. **Wrapper** (the default on macOS and Windows) substitutes the
known compilers with Bear's wrapper executable. Preload is
transparent to the build but cannot observe statically linked
executables, and it is unavailable on Windows and on macOS while
System Integrity Protection is enabled; forcing it there is a startup
error that names wrapper mode, not a silent fallback. Wrapper mode
works on every platform, but the build has to pick the wrapper up: a
"configure" step that discovers compilers must itself run under Bear
(see TROUBLESHOOTING).

## OPTIONS

**-c, \-\-config** *FILE*
: Path of the configuration file. It controls the interception method,
compiler recognition, source filtering, duplicate handling, and output
formatting (see CONFIGURATION). May be given before or after a
subcommand, once. Not accepted with `--compilers`.

**\-\-set** *KEY=VALUE*
: Override one configuration key for this run, on top of the file (see
One-off overrides under CONFIGURATION). May be repeated, and may be given
before or after a subcommand. Not accepted with `--compilers`.

**-o, \-\-output** *FILE*
: Path of the compilation database to write (default:
`compile_commands.json`). `-` is not accepted here, because in combined
mode standard output belongs to the build. To stream the database, use
`bear rewrite --output -` (see COMMANDS).

**-a, \-\-append**
: Merge into an existing output file. This is the default, so the flag
changes nothing; it names the behaviour for a script that wants to say
what it depends on. New entries are placed before the existing ones, so
a rebuilt file's newest invocation survives duplicate filtering and
replaces the stale entry (see `duplicates` under CONFIGURATION). The
merge drops an existing entry only when its source file is missing (see
`missing_sources`). An entry whose file still exists stays until a run
overwrites. A file removed from the build keeps its entry, and a second
build directory gives two entries per file under the default
`duplicates`. A run that adds nothing logs one info line, visible with
`RUST_LOG=info`.

**\-\-overwrite**
: Replace the output file with only this run's entries, and read nothing
from it. Use it to start a database from scratch. Giving it together
with `--append` is an error.

**-h, \-\-help**
: Print help.

**-V, \-\-version**
: Print version.


# COMMANDS

## bear intercept

Runs the build and captures execution events to a file, without
analyzing them.

**bear intercept** [*OPTIONS*] \-\-output *FILE* \-\- *BUILD_COMMAND*...

**-o, \-\-output** *FILE*
: Path of the event file to write. Required, and `-` is not accepted:
the build owns standard output, and there is no default event-file name.

## bear rewrite

Reads an event stream or a compilation database and writes the
compilation database. It runs no build, so it behaves as a plain
filter: diagnostics go to standard error, and both ends can be standard
streams.

**bear rewrite** [*OPTIONS*]

**-i, \-\-input** *FILE*
: Path of the event file or compilation database to read (default: `-`,
standard input). Bear tells the two apart by the content, never by the
file name: an input whose first non-blank character is `[` is a
compilation database, an input that is a run of JSON objects each
followed by a comma is a run of `-MJ` fragments, and any other input is
an event stream. Any producer of a conforming event stream can pipe
into it. When standard input is a terminal, or the input
turns out to be empty, a warning is printed on standard error.

: Bear reads each entry of a database as the compiler call it records,
run in its `directory`, with no environment, and treats it like an
intercepted call: a launcher is dropped, the `recognize` hints apply,
the flags are parsed, and the entries are rebuilt in the configured
form. A `command` is split as POSIX shell words, or with the Windows
command-line rules when Bear runs on Windows. A relative `directory`
is taken against the folder that holds the input file, or the current
directory for standard input, and the resolved directory is written.
Flags the producer's compiler took from the environment do not show up.

: An entry whose compiler Bear does not recognize gives nothing, as an
unrecognized call gives nothing in a build. To keep it, name the
compiler in a `recognize` hint: the entry is then parsed as that family.
A run that dropped such entries prints one warning at the end with the
count and this hint, and `RUST_LOG=info` lists each one. A run that
dropped none prints no such warning. An entry with both `arguments` and
`command`, or with neither, is invalid.

: A database with some invalid entries is read without them, and the
end-of-run warning counts them. A database that is not valid JSON is
read up to the break, with a warning. A database that is an empty JSON
array gives an empty database and a warning.

: Fragments are what Clang's `-MJ` option writes, one file per compiled
source. Concatenate them and pipe them in, for example
`find build -name '*.o.json' -exec cat {} + | bear rewrite`. Each
object is read as an entry of a database, with every rule above, and
the comma after the last one is fine. An empty fragment file adds
nothing. A run in which an object has no comma after it, or in which
fragments mix with event lines, is an input error.

: Give `-i` more than once to merge several inputs into one database.
Each is told apart on its own, so databases and event files mix.
Bear reads them in the order given, so the entries of an earlier input
come before those of a later one. When two inputs hold the same file,
`filter.duplicates` decides which entry survives: with the default
match, the earlier input's. Standard input may be one of them, but
naming `-` twice is a usage error. When any input cannot be read, Bear
reports it and writes nothing, and the previous output is unchanged.

: When the output file is also an input (`-i compile_commands.json` with
the default output), Bear rewrites it in place and does not merge the
existing output: an entry the rewrite drops is gone.

**-o, \-\-output** *FILE*
: Path of the compilation database to write (default:
`compile_commands.json`). Pass `-` to write to standard output; that
write is neither atomic nor appendable, so `--output -` together with
`--append` is rejected. Without `--append`, the default never merges
into standard output.

**-a, \-\-append**
: Same as in combined mode: merge into the output file, new entries
first. This is the default for a file. It is not the default for
`--output -`.

**\-\-overwrite**
: Same as in combined mode: replace the output file instead of merging
into it. Not accepted together with `--append`.

**\-\-no\-local\-lookups**
: The input comes from another machine. Bear does not
check that sources exist: the missing-source filter is off, whatever
`filter.missing_sources` says, and no diagnostic names it. Entries
already in the output file, when appending, are kept.

: Bear does not run a compiler to identify it. A `cc`, `c++`, or `CC`
with no configured family is parsed as Clang. Clang's flag table
includes GCC's, so a GCC call is read the same, except for a rare GCC
argument such as `-load` or a `-lazy...` library flag. Configure the
compiler's family in `recognize` to avoid this. A configured compiler
path matches only by the path as written, or by its file name when the
build invoked the compiler by that bare name. Bear resolves no path on
this machine.

: The settings that read this machine's files are rejected at startup,
and the error names the setting and the configuration file:
`entry.directory.path: canonical`, `entry.file.path: canonical`,
a `headers` section, and `entry.arguments.from_response_files:
true`. Leaving `entry.arguments.from_response_files` unset is fine: it
runs with inlining off under this option. A configuration file found
automatically applies as usual, so if it has one of these settings, pass
`--config` with another file.

## bear check

Reports what `bear rewrite` would change in compilation databases,
under the same configuration, and writes nothing.

**bear check** [*OPTIONS*]

**-i**, **\-\-input** *FILE*
: A compilation database to check. Repeat it to check several. The
default is `compile_commands.json` in the current directory. An events
file is a malformed command line, from a file or from standard input.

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

The last line is a plain summary with the command that fixes them. For
one database it rewrites that database in place. For several databases
it reads the same ones. It carries the options that change the result
(**-c**, **\-\-set**, **\-\-no-local-lookups**).

A change of shape only is not a finding: a `command` that would be
written as `arguments`, an `output` field that would be added, or flags
that would come from response files.

Entries of a compiler Bear does not recognize are findings too, since a
rewrite drops them. They share one warning. A `recognize` item for the
compiler keeps them; when there is no other finding, the last line says
that and gives no command:

    bear: warning: 2 entries of unrecognized compilers would be dropped; name one in recognize to keep it
    bear: 2 problems in 2 entries; fix with: a recognize item for the compiler

Inputs that hold no entry at all are an error, because there is nothing
to check:

    bear: error: nothing to check: compile_commands.json has no entries

A run without findings does not mean that the database is complete. Bear
checks the entries that are there, not the compiler calls that never
became one.

## bear explain

Shows how Bear reads each execution of its input, and what the output
stage does with it. It runs no build and writes no database. The input
is an event stream or a compilation database, told apart by content, as
in rewrite mode. Each execution is read in the context the input
recorded: its working directory, its environment, and its `PATH`. That
context changes the answer: which compiler `cc` is, the flags that come
from the environment, relative sources and response files.

**bear explain** [*OPTIONS*] [\-\- *COMMAND*...]

A bug report recipe is to intercept the build, pick the executions with
`jq`, and explain them:

    bear intercept -o events.json -- make
    jq -c 'select(.arguments | index("src/a.c"))' events.json | bear explain

**-i, \-\-input** *FILE*
: Path of an event file or compilation database to read (default: `-`,
standard input). Not accepted together with a command.

**\-\-json**
: Print JSON instead of text. The JSON is one array with an object per
execution. Its shape is not stable yet: field names and nesting may
change before it is settled with users. The text form is for people and
may change between releases.

**\-\-compilers**
: Print the compilers and launchers Bear recognizes, with a description
and, for each compiler, the family name (`as`) a configuration uses to
select it, then exit. It reads no configuration, so it is not accepted
with `--config`, `--set`, an input, `--json`, `--no-local-lookups` or a
command.

**\-\-no\-local\-lookups**
: Same as in rewrite mode: no program runs to identify a compiler (an
ambiguous name such as `cc` is read as Clang unless a `recognize` item
names its family). A command given after `\-\-` still uses Bear's own
environment.

**\-\- *COMMAND*...**
: Explain one command, in the current directory and with Bear's own
environment, instead of reading an input. It is a shorthand to try a
command line. Its context is not the build's, so for a bug report use
recorded events.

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
entry is valid. Duplicate detection and the missing-source check do not
run, and the block says so. Merging into an existing database does not
apply, since explain mode writes none. A block for a database entry says
that the environment is not recorded.

The configuration is read as in the other modes, so `recognize` and
`filter` shape the explanation as they shape a rewrite. Bear exits 0
when it could read the input, whatever the outcome of each execution.

## bear parse

Produces the compilation database from a log of the commands a build
ran or would run, without running anything. The format of the log is a
required word, and the formats are:

`sh`
: Shell command text, such as the output of `make -n`.

`strace`
: The log of `strace -f`, recorded on Linux.

A missing or unknown format is a usage error (exit status 2). The input
is never sniffed: a log read under the wrong format gives skip warnings
or an empty database.

**bear parse** *FORMAT* [*OPTIONS*]

## bear parse sh

Parses shell command text. Typical input is a build system's dry-run
output, such as `make -n`, or a saved build log:

    make -n | bear parse sh

**bear parse sh** [*OPTIONS*]

**-i, \-\-input** *FILE*
: Path of the shell text to parse (default: `-`, standard input).

**-o, \-\-output** *FILE*
: Path of the compilation database to write (default:
`compile_commands.json`). Pass `-` to write to standard output; that
write is neither atomic nor appendable, so `--output -` together with
`--append` is rejected. Without `--append`, the default never merges
into standard output.

**-a, \-\-append**
: Same as in combined mode: merge into the output file, new entries
first. This is the default for a file. It is not the default for
`--output -`.

**\-\-overwrite**
: Same as in combined mode: replace the output file instead of merging
into it. Not accepted together with `--append`.

**-C, \-\-directory** *DIR*
: Initial working directory for the parsed commands. Use it for input
captured elsewhere (a CI log, a dry run from another checkout). Give an
absolute path. For a log from another machine, pass the directory as it
was on the other machine (see `--no-local-lookups`).

**\-\-no\-local\-lookups**
: Same as in rewrite mode. In addition, Bear's own environment is not
used: only a `VAR=value` word in front of a command applies to that
command.

The commands recognized in the text go through the same semantic
analysis and output stage as an intercepted build, so the configuration
applies exactly as in combined mode. Parsed commands that are not
compiler invocations (`ar`, `mv`, `mkdir`) simply produce no entries.

It understands a documented subset of POSIX shell syntax: word splitting
and quoting; the `;`, `&&`, `||`, `&`, and `|` separators; comments;
redirections; `cd`, `pushd` and `popd`; brace groups (`{ ...; }`, whose
`cd` persists past the closing brace); simple variables (`NAME=value`,
then `$NAME` or `${NAME}`, when the value is known for sure); and
make's `Entering directory` / `Leaving directory` markers, which track
the working directory across a recursive build. Sub-makes print these
markers by default; run `make -nw` to have the top-level make print
them too, so the log itself names the build root. Anything outside that
subset is skipped and reported on standard error with its line number
and reason. This covers subshells, command substitution, a `$NAME` with
no known value, other parameter expansion, globs in the executable
position, here-documents, unterminated quotes, function definitions, and
shell keywords such as `if` or `for`. A skip covers the command it is
in, or the rest of its line. A subshell or an unterminated quote skips
the whole line. A command before the skip on the same line still counts.
When a `cd` cannot be followed (`cd $X`, a bare `cd`), the working
directory is unknown, and commands are skipped until an absolute `cd`
or a make marker sets it again. The run succeeds as long as at least one
line parsed as a command.

Interception remains the higher-fidelity default: it observes the
`exec()` calls a build really makes, while `bear parse sh` reconstructs
approximate events from text the build system chose to print. A dry run
can omit commands (recursive make does not always propagate `-n`, and
commands behind not-yet-generated sources never print); the environment
and `PATH` used to resolve bare executable names are the parse-time
ones, not the real build's; and only POSIX `sh` text is supported.
Prefer `bear -- <build command>` whenever the build can actually be run.

Entries are reconstructed from the text alone, but the output filters
still see this machine's file system. With the default
`filter.missing_sources: drop`, a log whose sources are absent gives
an empty database, and Bear prints a warning saying so.

For a log from a CI runner, a container, or a colleague's machine, pass
`--no-local-lookups`. Commands before the first directory change in the
log, and every command of a log without directory changes, run in the
initial working directory. Pass `-C` with the directory as it was on the
other machine, or those entries carry the directory Bear runs in. `-C`
is taken as written and is not checked. Write source filter rules and
compiler paths in the configuration as the paths appear in the log.

## bear parse strace

Produces the compilation database from the log of `strace -f`, the way
`bear parse sh` does from shell text. Use it for the builds that
interception cannot see: statically linked tools, setuid programs, and
builds that scrub the environment. The log is recorded on Linux, and
Bear reads it on every host. Record the build like this:

    strace -f -v -s 65535 -y -o build.log \
      -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork \
      make
    bear parse strace -i build.log

**bear parse strace** [*OPTIONS*]

The options are those of `bear parse sh`: `-i`, `-o`, `-a`,
`--overwrite`, `-C`, `--no-local-lookups`, `-c` and `--set`. `-C` is the
directory of the first process of the log, which the log does not hold.

Every `execve` and `execveat` call that succeeded is an execution, as
strace printed it, with its escapes decoded. A call that failed (`make`
searching `PATH`) is not a command that ran, and gives nothing. A call
that strace split into an unfinished and a resumed line is joined. Lines
of other system calls, signals and exits give nothing and no warning.

Each process has a working directory. The first process starts in `-C`,
or in the directory Bear runs in. A child starts in the directory of its
parent at the fork, which Bear reads from the `clone`, `clone3`, `fork`
and `vfork` lines. A `chdir` that succeeded moves the process, and so
does a `fchdir`, when `-y` made strace print the path of the descriptor.
Record with `-y`, or a `fchdir` leaves the directory unknown.

The log holds the environment of each exec when it is recorded with
`-v`, and then environment-derived flags such as `CPATH` work as in
every mode. Without `-v` each exec has an empty environment, and Bear
prints one warning. Bear's own environment is never used.

strace shortens long strings and lists unless `-s` is large. An exec
whose program path or arguments strace shortened (shown with `...`) is skipped with a warning that
names the line, because an entry with a cut path would be wrong. After
the warnings, Bear prints one warning that counts those execs and shows
how to record the build in full. An environment variable that strace
shortened is not used, but its exec stays. Bear warns about it when the
variable matters to the build, such as `CPATH`. A line that is not strace output, an
unfinished call that never resumed, and an exec in a process of unknown
directory are skipped with a warning too. The run fails, as in `bear
parse sh`, when the log is not empty and every exec record was skipped
or none was present.

Fidelity is bounded by what was recorded. An exec that strace did not
follow, or a log cut short, gives no entry.

## bear config init

Prints a starter configuration file on standard output and exits. Save
it with a redirect:

    bear config init > bear.yml

**bear config init**

Only `schema: 5` is live. Every other key appears as a comment: the
settings at their defaults, and the lists of rules as examples. Saved
as is, the file means the built-in defaults, so the user uncomments
what to change.

Bear reads no configuration file and writes no file. `--config` and
`--set` do not apply: naming a file or giving an override is a usage
error.

## bear config show

Prints the configuration Bear would use for a run, as YAML, and exits.
Bear reads the output back as the same configuration. It runs no build
and writes no file.

**bear config show** [**\-\-config** *FILE*] [**\-\-set** *KEY=VALUE*]...

The first line is a comment that names the file and how Bear found it:
named with `--config`, in the current directory, in a directory above
it, or in the user configuration directory. With no file it says the
built-in defaults apply. When relative paths in the file have a start
directory, a second comment names it. Relative source rules print
as Bear uses them, so they show as absolute paths.

A trailing comment says where a value came from. `# default` marks a
setting the file leaves out, and `# --set` marks one that an override
set. A value from the file has no comment. Interception `mode` shows
the default of this platform. A list of rules that is off, and a
section that is not written, show as one comment line, such as
`# tools: none`, `# sources: none`, `# recognize: none`,
`# socket: default` and `# headers: off`. `base` shows only when set.

`--config` and `--set` work before or after `show`. A file that cannot
be used, or an override that is wrong, is the same error as in every
other mode, the exit status is non-zero, and standard output is empty.
So `bear config show > /dev/null` checks a file without a build. Do not
redirect the output onto the file Bear reads: the shell empties that
file first.


# OUTPUT

Bear writes a JSON compilation database conforming to the Clang JSON
Compilation Database specification (see SEE ALSO): a JSON array of entry
objects with the following fields.

**directory**
: The working directory of the compilation.

**file**
: The main translation unit source file.

**arguments**
: The compilation command as an array of strings. This is the default;
Bear prefers it over `command` because it avoids shell-escaping issues.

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
produces one entry per source, each carrying the complete invocation's
arguments (every source of the module, not just its own). This matches
the shape CMake emits and SourceKit-LSP consumes: in whole-module
compilation each file's semantics depend on every other source. The
repeated argument data is expected, not a bug. The internal
`swift-frontend` jobs that `swiftc` spawns are filtered out
automatically.
- **valac**: one entry per `valac` invocation (valac compiles all of a
target's `.vala`/`.gs` sources together as one unit); the entry's `file`
is the first source and every source is kept in the command. Since valac
transpiles to C and compiles the result, the database also contains
entries for the generated C files (see TROUBLESHOOTING for the clangd
consequences).


# CONFIGURATION

Bear reads a YAML configuration file, found by search (see FILES) or
named with `--config`. Without one, built-in defaults apply. A file that
is written at all must say `schema: 5`; every section below it is
optional. A key Bear does not know is an error. The message names the
file and the full key, and suggests the closest known key when one is
close. The example below shows every section. `bear config init` prints a starter
file with every key in comments, and `bear config show` prints what Bear
would use for a run:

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

Every value above is illustrative; the non-default ones are annotated
inline. Each section below states its actual defaults. A file with no
`filter` section still drops entries whose source is missing and
duplicate entries, because `filter.missing_sources` and
`filter.duplicates` have defaults. A schema 4 file is rejected with a
message that points to the migration guide,
<https://rizsotto.github.io/Bear/guides/migrate-to-schema-5.html>.
A JSON Schema for editors is at
<https://rizsotto.github.io/Bear/reference/bear-schema-5.json>.

## base

An absolute path. Relative paths and relative patterns in the file
(`filter.sources`) start from it. Without it they start from the
directory that holds the file, for a file named with `--config` and for
a found file alike. A file found in the user configuration directory
belongs to no project and has no such directory, so it needs `base` when
it holds a relative path or pattern; without it Bear stops before any
work and names the file and the setting. Absolute paths, and patterns
that start with `**`, ignore it. `recognize` and `filter.tools.exclude`
are not joined: they match as the build wrote them.

## intercept

Controls the interception method (see DESCRIPTION for the trade-offs):

- **mode**: `preload` (default on Linux and the BSDs) or `wrapper`
(default on macOS and Windows; works everywhere).
- **socket**: Where the report socket lives and who may use it. Both
methods report each execution to Bear over a UNIX domain socket, except
on Windows, where Bear listens on the loopback interface and this
section is a configuration error. Bear makes a directory named
`bear-` followed by eight hex digits inside a base directory, puts the
socket there, and removes both when it ends. Without this section, the
base is the first of `XDG_RUNTIME_DIR`, `TMPDIR` and `/tmp` that is set
and works. If none works, Bear reports over the loopback interface. A
`socket.dir` turns that fallback off: when the socket cannot be made
there, Bear does not run the build and exits with an error.
`socket.access` alone keeps it.
  - **socket.dir**: The base directory. It must be an absolute path to
  a directory that exists. Bear tries no other base.
  - **socket.access**: `owner` or `all`. With `owner`, only the user who
  runs Bear can connect (the directory is mode 0700). With `all`, every
  user can (directory mode 0711, socket mode 0777), so a build step that
  runs as another user is still captured. With `all`, the base and every
  directory above it must let other users enter. A default base that
  does not is skipped, and a `socket.dir` that does not is an error.
  Default: `owner`, or `all` when Bear runs as root.

## recognize

Hints for compiler recognition. Bear recognizes GCC- and Clang-compatible
drivers (including cross-compiler prefixed names), the common vendor
compiler drivers and standalone assemblers, `swiftc` and `valac`,
compiler launchers, and MPI compiler wrappers. Run
`bear explain --compilers` for the full list of recognized
compiler names, each with the `as` value it maps to.

A few recognition behaviors are worth knowing. Compiler launchers
(`ccache`, `distcc`, `sccache`, `icecc`) are dropped from the recorded
command: `ccache gcc -c main.c` produces an entry for `gcc -c main.c`.
MPI compiler wrappers are recorded as invoked, not expanded to the
compiler they wrap; Clang tooling that needs the wrapper's baked-in
include paths can point at it directly, for example with clangd's
`--query-driver`. C++20 module-interface units (`.cppm`, `.ixx`, and
similar) are recognized as sources, while precompiled `.pcm` artifacts
never appear as an entry's `file`. Sources are known by extension,
unless the call names their language with the compiler's own flag
(`-x c`, `/Tc`, `/TC`): then the files it covers are sources whatever
their extension, so `cc -x c -c gen.inc` gets an entry.

In wrapper mode Bear wraps a set of programs, and this section can only
add to it. The set is every compiler Bear recognizes by its built-in
names on PATH at startup, the programs named in the compiler environment
variables (`CC`, `CXX`, and similar), and the items of this section that
are paths (wrapped under their file name) or names (the first program
with that name on PATH). A name pattern adds nothing, so a pattern that
matches every name does not wrap the shell. An item that does not exist
is skipped. When two programs have the same file name, the one named in
a compiler environment variable wins, then a path item, then a name item,
then the PATH scan; Bear warns when an item you listed loses. No item
removes a program from the set. Preload mode is unaffected: it
intercepts every executed program regardless of this section.

Use this section when a compiler is not recognized, or is recognized
wrongly. The value is a list of items:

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
`as` names shown by `bear explain --compilers`. A launcher is
not a valid value, and Bear refuses the item. Launchers (`ccache`,
`distcc`, `sccache`, `icecc`) are recognized by their own name only.

The generic names `cc`, `c++`, and the HPE Cray PrgEnv wrapper `CC` are
classified by probing the executable's `--version` output, since the
same basename can be a different compiler depending on the platform or
the loaded environment module. When the probe cannot classify the
executable, override it:

```yaml
recognize:
  - match: /usr/bin/cc
    as: clang
```

## filter

Every way an entry can be dropped. A list a filter does not name drops
nothing. `duplicates` and `missing_sources` are not lists of patterns, so
they carry defaults.

- **tools.exclude**: A list of names, name patterns or paths. An entry
whose tool matches one of them is dropped. The tool is the compiler as
recorded, or the compiler after a launcher (`ccache nvcc -c k.cu` is
`nvcc`). The syntax is the one of `recognize.match`, with one
difference: a path matches only that path, never another call of the
same file name, and not the bare name. A name or a name pattern matches
the file name in any directory. The list also applies to entries read
from an existing database when appending. An item that is a launcher
(`ccache`, `distcc`, `sccache`, `icecc`), bare or as a path, is an
error: list the compiler it runs instead. A masquerade path such as
`/usr/lib/ccache/gcc` is valid, because its file name is a compiler,
and it matches entries recorded with that path. This key does not change
what gets wrapped.
- **sources.include**, **sources.exclude**: Lists of rules that keep or
drop an entry by the path of its source file. A relative `file` is joined
to the entry's `directory` first, and `.` and `..` are folded by text. A
rule is one of three forms. A path (it has a `/`) names a file or a
directory and matches it and everything below it, by whole components.
A pattern holds `*`, `?` or `[`; without a `/` it matches the base name,
with a `/` it matches the full path or a parent directory. A `*` or `?`
does not cross a `/`; a `**` component does. A bare name (no `/`, no
pattern character) matches a file or directory of that name at any
depth, also in the directories above the project: `build` drops every
file of a project checked out under `/build`. To mean one directory,
write its path, such as `./build`. Paths decide first: of the path rules
that contain the file, the deepest one decides, an include rule keeps it
and an exclude rule drops it, whatever the order of the lists. A file no path rule
contains is dropped when the include list is not empty, and kept
otherwise. So `exclude: [./tests]` with `include: [./tests/integration]`
keeps only the integration tests; write
`include: [., ./tests/integration]` to keep the rest of the project too, or
`/` in place of `.` to keep files outside the project as well.
Patterns and bare names are allowed in the exclude list only. They run after the
paths, drop a file the paths kept, and no include rule brings it back.
Matching is case-sensitive on every platform and does not touch the file
system: symlinks are not resolved. Paths are compared after
`entry.directory.path` and `entry.file.path` formatting and before
remapping. An empty item, a
malformed pattern, a pattern or a name in the include list, or the same
path in both lists is an error. A relative path, and a
relative pattern with a `/`, starts from the directory of the file, or
from `base` (see base). `src/test` and `./src/test` mean the same.
- **duplicates**: A list of entry fields to compare (`file`,
`arguments`, `directory`, `command`, `output`). Two entries are
duplicates when all of the configured fields match; the first occurrence
is kept. The default is `directory` and `file`, so one entry is kept per
source file per directory, regardless of arguments; when a build
compiles the same file with different flags, add `arguments` to keep an
entry per configuration. Combined with appending (new entries first),
the default means a rebuilt file's newest invocation replaces its stale
entry. `command` and `arguments` cannot both be listed, and the list
cannot be empty.
- **missing_sources**: `drop` (default) or `keep`. With `drop`, an entry
whose source file is missing from the file system is dropped. A
relative `file` is checked against the entry's `directory`. A file that
cannot be checked (for example, access to a parent directory is denied)
counts as missing. The check runs when each entry is written, so in
combined mode a file the build deletes after compiling it is usually
kept, while in rewrite and parse mode it is dropped. Entries read
when appending are checked the same way, so `bear -- true`
trims entries for files that are gone. The `--no-local-lookups` option
of `bear rewrite` and `bear parse sh` turns the check off, whatever
this key says.

## entry

The shape of each entry.

- **directory.path**, **file.path**: How to format the path in these
fields: `as-is` (default, no transformation), `canonical` (resolve
symlinks; requires the path to exist), `absolute`, or `relative`
(`file.path` only, relative to the `directory` field). The `canonical`
format is rejected with `--no-local-lookups`.
- **arguments.write_as**: `arguments` (default) writes the
`arguments` array. `command` writes the `command` string, for consumers
that read only that field.
- **arguments.from_response_files**: Replace `@file`
response-file references with the file's tokenized contents (resolved
relative to the compilation's working directory, expanded recursively,
using the compiler's quoting convention). Enabled by default. With
`--no-local-lookups` it is always off, and an explicit `true` is an
error. When off, an `@file` argument is recorded verbatim. A missing or
unreadable file is left literal with a warning. Some build tools delete
the file once the compile is done (Ninja does), so a later
`bear rewrite` run may find it gone.
- **arguments.from_environment**: Fold compiler environment
variables that act as implicit flags into the arguments. GCC/Clang
header-search paths (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`,
`OBJC_INCLUDE_PATH`) become include flags, and MSVC's `CL` / `_CL_`
become leading / trailing options. Enabled by default; set to `false` to
record only the command-line flags. (Unrelated to the `CC="gcc -std=c11"`
convention handled during interception; see TROUBLESHOOTING.)
- **output.include**: Write the `output` field. Enabled by default.
- **paths.remap**: A list of rules, each with `from` and `to`, both
required. A path under `from` moves under `to`, so a database recorded
in a container resolves on the host. Without rules, no path changes.
The rule applies to `directory`, `file` and `output`, and to the source
and output paths in the arguments. It matches whole path components
(`/src` does not match `/srcx`), and when two rules match, the longer
`from` wins, whatever their order. `from` must be an absolute path.
A relative `to` starts from the directory of the file, or from `base`
(see base), so a committed rule from `/src` to `.` means the project
directory on every machine. A rule in `--set` starts from the directory
Bear runs in. Paths in other flags, such as `-I`, `-isystem` and
`--sysroot`, are not changed. Remapping runs after the filters, the
`missing_sources` check and `headers`, which see the paths as the build
wrote them, and before `duplicates`, so an entry for `/src/a.c` and an
existing one for the remapped path count as one file. Remapping needs no
file on this machine, so `--no-local-lookups` accepts it. A run that
appends to a database that has entries, and reads this machine's files,
is an error with rules set: the old entries carry paths from the other
side, and the checks would drop them. Use `--overwrite`, or capture
without rules and run `bear rewrite --no-local-lookups` on the host (see
EXAMPLES).

## headers

Editors and linters often need compile flags for header files, not only
for the translation units that were compiled. When the section is
written, Bear synthesizes an entry for a header by cloning the arguments
of a compiled C/C++/Objective-C translation unit, with the source path
replaced by the header path and the output flag removed. Without the
section there are no header entries. Rejected with `--no-local-lookups`.

- **from**: Required. How headers are discovered and which translation
unit donates the flags. An empty `headers` section is an error that
lists both choices:
  - `siblings`: headers receive an entry cloned from a
compiled source in the same directory. A symlink to a header gets an
entry under the symlink's path. Zero prerequisites, but the flags
are approximate, and headers in directories without compiled sources
(the split `include/` + `src/` layout) get nothing.
  - `dependency-files`: reads the make-style `.d` dependency files the
build already emitted (for example via `-MMD`) and synthesizes an entry
for each header prerequisite that resolves inside the compilation's
working directory. Accurate, and reaches headers in other directories,
but requires the build to have left dependency files on disk.

The header extension set is fixed (the built-in C-family headers).
Synthesized entries pass through duplicate detection like any other
entry, so a header with a real compilation entry is not duplicated.


## One-off overrides

**\-\-set** *KEY=VALUE* changes one key for one run, for a CI line or an
experiment, without editing the file. *KEY* is the dotted path of the
key, as in `filter.sources.exclude`. It names a setting or a section,
never a position in a list. *VALUE* is YAML, so a list is written
`--set 'filter.duplicates=[file]'` and a mapping
`--set 'filter={missing_sources: keep}'`.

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
  `--set base=$PWD`.
- `base` must be absolute, so `--set base=.` is an error.
- An error about an override names it, as in `--set filter.sourcez`,
  where an error about the file names the file. A key Bear does not know
  gets the same suggestion as in a file. A command line with no `=`, or
  with an empty key, is a usage error.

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
line exits 2. So a caller tells a stale database from a failed run.

In explain mode, Bear exits 0 when it could read the input, whatever
the outcome of each execution, and non-zero when it cannot read it.

In parse mode, Bear exits 0 when the input could be parsed - even
when the database comes out empty because the text named no compiler
invocations - and also on empty input (with a warning on standard
error). It exits non-zero when every non-empty input line was skipped,
so a run that understood nothing cannot pass for a successful one.

If Bear itself encounters an internal error, it exits non-zero
regardless of the build command's status.

Bear 5.0 removed two run modes: `bear semantic` is now `bear rewrite`,
and `bear parse-sh` is now `bear parse sh`. The compiler list that
`bear semantic --print-compilers` printed is `bear explain --compilers`.
A command line that still uses an old name exits 2, and the error names
the replacement. This message goes away after 2027.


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
explain mode, parse mode, and the time Bear writes the output. Bear removes its
temporary files, leaves an output file as it was, and ends by the
signal. Entries already written to standard output stay written.
Before it ends, Bear prints one line on standard error: `bear: warning:
interrupted by <SIG>; stopped before finishing`. On Windows the name is
`Ctrl-C` or `SIGTERM`.

If a signal reaches Bear while the build runs, the build was interrupted.
When appending, which is the default, the existing output stays as it
was. With `--overwrite`, the captured entries replace it. When the interrupted build does not exit
0, Bear prints one warning on standard error. The text depends on the
case:

- Appending, and the output existed: `<output> is unchanged`.
- Appending, and the output did not exist: `<output> was not written`.
- Overwriting: `<output> was replaced with a partial result`.
- Intercept mode: `<output> holds the events captured so far`.

Each line starts with `bear: warning: the build was interrupted;`. A build
that exits 0 always publishes and prints no warning. A build killed by a
signal that did not go through Bear is a failed build, and a failed build
publishes.

See EXIT STATUS for how Bear ends.


# ENVIRONMENT

**XDG_RUNTIME_DIR**, **TMPDIR**
: Bear makes the directory for its report socket under the first of
these that is set and works, else under `/tmp`. The `intercept.socket.dir`
key overrides them. See CONFIGURATION.

**RUST_LOG**
: Selects the diagnostic format and verbosity on standard error. When
unset, Bear uses the UNIX style, `bear: message` (and `wrapper:` or
`preload:` from its helper processes), showing warnings and errors only.
When set to a level (`error`, `warn`, `info`, or `debug`, in increasing
verbosity), Bear switches to a developer format that tags every line with
a timestamp, the level, the emitting process and its pid, and the source
location. Debug output is essential for troubleshooting; see
TROUBLESHOOTING.


# FILES

The configuration file `bear.yml` is searched in the following
locations, in order; the first file found is loaded:

**`./bear.yml`**
: The current working directory.

**`../bear.yml`**, and so on up to the file system root
: Each parent directory, nearest first. Run from a subdirectory of the
project, Bear finds the file at the project root.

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
discovers the wrapper as the compiler; discard that run's output:

    bear -- cmake -B build
    bear -- cmake --build build

Capture once, analyze many times. This allows trying output
configurations without rebuilding:

    bear intercept --output events.json -- make
    bear rewrite --input events.json
    bear --config strict.yml rewrite --input events.json --output strict.json

Find out why a source file is missing from the database. Pick its
execution from the captured events and explain it:

    jq -c 'select(.arguments | index("src/a.c"))' events.json | bear explain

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

Merge the databases of several build directories. The earlier input
wins when two hold the same file in the same directory:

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

For a recursive Make build, add `-w`. The top-level make then prints
`Entering directory` markers too, and parse sh resolves every command
against the right directory:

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

The most common cause is that the build executed no compiler: an
incremental build with everything up to date runs nothing. Bear
intercepts executed commands only; it does not read the build files.
Run a clean build.

In wrapper mode, a "configure" step that detects compilers captures the
real compiler path before Bear can substitute the wrapper. Run the
configure step under Bear too (discarding that output), then run the
build under Bear.

## Compiler variables with flags

In wrapper mode Bear accepts the GNU Make convention of a compiler
variable carrying a trailing flag or two (`CC="gcc -std=c11" make`): it
splits the value on whitespace, resolves the first token as the
compiler, and rewrites the variable so the build still sees the flags.
This is a Unix / GNU Make convention; native Windows build systems
(MSBuild, `nmake`) do not consume `CC`/`CXX` from the environment. For
anything beyond simple whitespace-separated tokens (quoting,
metacharacters, substitutions), use `CFLAGS` / `CXXFLAGS` / `LDFLAGS`
instead; Bear passes those through untouched.

## Preload errors in cross-compilation

An error like `version 'GLIBC_2.33' not found (required by
.../libexec.so)` means Bear's preload library was built against a newer
glibc than the one the SDK's compilers load: the library must be
ABI-compatible with the libc of the intercepted process, not only with
the host's. Use a Bear build linked against a glibc no newer than the
SDK's. The project wiki's Troubleshooting page lists diagnostic
commands.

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
