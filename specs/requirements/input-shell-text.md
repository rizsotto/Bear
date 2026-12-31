---
title: Compilation database from shell command text
status: implemented
---

## Intent

A user has the text a build system prints when asked to show commands
without running them, such as `make -n` output or a saved build log.
The user wants a compilation database from it in one step, without
paying for a full build:

```sh
make -n | bear parse sh
```

Parse-sh mode is parse mode with the shell text format. It rebuilds the executions the text describes. They go
through the same semantic analysis and output stage as in every other
mode that writes a database. The database is the mode's only product.

This is a best-effort front-end, not a replacement for interception.
Interception sees real `exec()` calls and stays the recommended path.
Parse-sh mode rebuilds approximate executions from text the build
system chose to print, so its fidelity is bounded by that text. The man
page and the known limitations below must say so.

## Acceptance criteria

### Mode shape

- The shape shared by every log format (input and output defaults, the
  caller-set initial working directory, the best-effort rule) is owned
  by [`input-log-parsing`](input-log-parsing.md). The criteria below
  are its shell-text instances.
- Streaming the database to standard output is owned by
  [`output-json-compilation-database`](output-json-compilation-database.md).
- **Given** an existing database and new shell text, **when** the user
  runs the mode against the same destination while appending, **then**
  the result is the merged set owned by [`output-append`](output-append.md).
- **Given** the zlib fixture and a configuration that widens duplicate
  detection to compare full argument lists, **when** the user supplies
  it, **then** the database keeps the entries the default duplicate
  detection folds away, and the skip report on standard error is the
  same with and without it.
- **Given** the line `gcc -c foo.c` from a log captured elsewhere and a
  caller-set initial working directory of `/custom/build`, **when** the
  mode parses it, **then** the entry's directory is `/custom/build`, not
  the mode's own working directory.
- Parsed commands that are not compiler calls (`ar`, `ln`, a linker
  line) appear nowhere.

### Candidates

- **Given** the line `gcc -c foo.c` in a file named `build.sh`, **when**
  the user runs the mode with `build.sh` as input and `db.json` as
  output, **then** `db.json` holds exactly one entry: file `foo.c`,
  compiler spelled `gcc`, directory the mode's working directory.
  Standard output carries nothing.
- Each line that lexes as a simple command yields one candidate
  execution, except `cd` (see the table). The parser does not decide
  what a compiler is. Compiler recognition and output validation decide
  which candidates become entries, as for intercepted executions. A
  candidate that is not a compiler gives no entry and no diagnostic.
- **Given** input whose only line is `mv objs/a.o a.lo`, **when** the
  mode parses it, **then** no line is skipped, no diagnostic names the
  line, and the database is written empty. The exit code is owned by
  [`cli-exit-codes`](cli-exit-codes.md).
- A candidate's executable is the first word that is not a leading
  assignment, taken as written. Bare names stay bare.
- A candidate's environment is the mode's own environment at parse time,
  with that command's leading `VAR=value` words laid over it. When the
  input is declared to come from another machine, the base is empty
  and only those words count (`cli-input-from-another-machine`). It reaches
  semantic analysis as an intercepted execution's environment does,
  seen through [`output-env-derived-flags`](output-env-derived-flags.md).
- **Given** the line `CPATH=/opt/include gcc -c foo.c -o foo.o >/dev/null 2>&1`
  and environment-derived flags enabled (the default), **when** the mode
  parses it, **then** the entry names the compiler `gcc`, its arguments
  carry no redirection words, and they include an include flag for
  `/opt/include`.
- The working directory of each candidate is tracked and becomes the
  entry's directory. It starts at the mode's own working directory, or
  at the caller-set one. A candidate whose directory is unknown gives
  nothing (see unknown directory).

### Shell subset

The mode handles a small, fixed subset of POSIX `sh`. A construct marked
skipped is reported (see skip reporting), and the mode never guesses at
its meaning. How much a skip covers depends on the construct. A skip
never reaches back: a command that came before it on the same line still
counts.

- **Command skip.** Only that command gives nothing. Commands before and
  after it on the line count.
- **Skip from here on.** That command and the rest of the line give
  nothing. Commands before it on the line count.
- **Whole-line skip.** Nothing on the line gives anything, because the
  text may belong to a quote or a subshell opened on an earlier line.

| Construct | Handling |
|---|---|
| Word splitting on unquoted whitespace | Handled |
| Single quotes, double quotes, backslash escapes | Handled |
| Line continuation (backslash-newline) | Handled. The lines join into one |
| Separators: newline, `;`, `&&`, `\|\|`, `&`, `\|` | Handled. Each command is a candidate, both sides of a pipe included |
| Comments (`#` to end of line), blank lines | Handled. They produce nothing |
| Leading `VAR=value` words | Handled. Environment for that command, never the executable. A value may use `$NAME` (see variables) |
| A line of only `VAR=value` words | Handled. It sets the variable for later `$NAME` and gives no candidate (see variables) |
| Redirections (`>`, `>>`, `<`, `2>`, `2>&1`, `>/dev/null`, and the like) | Handled. Removed from the words. The target word is discarded unread, so an expansion or substitution inside it does not skip the command |
| Unterminated quote or substitution in a redirection target | Skipped, whole line |
| Brace group `{ ...; }` in command position | Handled. The braces give no candidate. The commands inside share the shell state, so a `cd` inside persists after `}`, as in `sh`. Groups may nest and span lines |
| `}` with no open group | Skipped from here on, as unbalanced braces |
| Input ending with a `{` still open | Reported as a warning that names the line the `{` opened on. It is not a skipped line, and the commands inside the group are kept |
| `cd <dir>` | Handled when the directory word is fully known and has no glob. Updates the working directory for later commands and gives no candidate, since `cd` is a builtin that interception never sees. Otherwise the working directory becomes unknown (see unknown directory), and the command is skipped |
| Bare `cd` | The working directory becomes unknown, since `sh` goes to `$HOME`. The command is skipped |
| `cd -` | Handled when a previous directory is known: restores it. Otherwise the working directory becomes unknown, and the command is skipped. The `-` is never a directory name |
| `pushd <dir>` and `popd` | Handled. `pushd` saves the working directory and goes to `<dir>`, resolved as for `cd`. `popd` goes back to the saved one. Neither gives a candidate, and neither changes what `cd -` goes back to. `popd` with nothing saved goes to the start directory, where `bash` would stay. Any other form (bare `pushd`, `pushd +N`, `pushd -n`, `popd` with arguments) makes the working directory unknown, and the command is skipped |
| make's `Entering directory '...'` and `Leaving directory '...'` markers | Handled, as an explicit extension to `sh`. They act as `pushd` and `popd`, so recursive `make -n -w` output tracks directories |
| Subshell `( ... )` | Skipped, whole line. It runs in a child shell, unlike a brace group |
| Command substitution (backticks, `$(...)`) | Skipped, command |
| Parameter expansion `$NAME`, `${NAME}` | Handled when the name has a known value (see variables). Otherwise skipped, command |
| Other parameter expansion (`${NAME:-x}`, `$1`, `$@`, `$?`, and the like) | Skipped, command |
| Glob in the executable word | Skipped, command |
| Here-document | Skipped from here on |
| Shell keyword (`case`, `for`, `while`, `if`, and the like) in command position | Skipped from here on |
| Function definition (`function f`, `f() {`) | Skipped from here on |
| Unterminated quote | Skipped, whole line |

#### Unknown directory

When Bear cannot follow a directory change, the working directory is
unknown. This happens after a `cd` it cannot follow, a bare `cd`, a `cd -`
with no known previous directory, and an unsupported form of `pushd` or
`popd`. While it is unknown, a command that would give a candidate is
skipped, with the unknown directory as the reason. A relative `cd` keeps
it unknown. The directory is known again after an absolute `cd`, after a
`pushd` to an absolute path (every make marker is one), and after a
`popd` that restores a known directory.

#### Variables

`$NAME` and `${NAME}` are replaced by the text the name was set to
earlier in the input. Bear does this on a best-effort basis, and it
refuses whatever it cannot be sure of. It does not use its own
environment: that may belong to another machine than the build.

- A name is known when a `NAME=value` line set it, and every part of the
  value was known. A value with an unknown name, or a substitution,
  leaves the name unknown. A glob character in a value is plain text.
- An unknown name skips the command that uses it.
- An assignment that may not have run, or may have run in a child
  process, is not trusted, and the name becomes unknown. This is an
  assignment after `&&`, `||` or `|` (also from a line before), before
  `|` or `&`, or inside a brace group.
- An unquoted `$NAME` that is a whole word splits on whitespace into
  several words. Quoted, it is one word as is. An unquoted `$NAME` next
  to other text skips the command when its value has whitespace. An
  unquoted `$NAME` whose value has a glob character skips the command.
- After an assignment to `IFS`, an unquoted `$NAME` skips its command.
- A command's words use the names as they were before its own leading
  `VAR=value` words apply. Those words are read left to right, and each
  can use the ones before it. They apply to that command only.
- `unset NAME`, `read NAME` and `export`, `readonly`, `local`, `declare`
  or `typeset` with `NAME=value` make the name unknown, also when the
  command is skipped. `.`, `source` and `eval` make every name unknown,
  and so does a name list that does not resolve (`unset $X`). So does a
  command that starts with `printf -v`, `getopts`, `let`, `mapfile`,
  `readarray`, `command` or `builtin`, also when the command is skipped.
- Every name becomes unknown on a skipped line, on a make marker, on
  `pushd` and `popd`, and after a function definition. After a function
  definition, no name resolves for the rest of the input.

#### Criteria

- **Given** this input,

  ```sh
  gcc -DNAME='a b' -c \
    foo\ bar.c && ar rc libz.a foo.o | tee log  # archive it

  gcc -c baz.c >/dev/null 2>&1 || true
  ```

  **when** the mode parses it, **then** the database has exactly two
  entries: `foo bar.c` with the single argument word `-DNAME=a b`, and
  `baz.c` with no redirection words. `ar`, `tee`, and `true` give no
  entries, the comment and the blank line give nothing, and no line is
  skipped.
- **Given** the lines `gcc -c foo.c > $(logdir)/x.log` and
  `cmd > 'oops`, **when** the mode parses them, **then** the first gives
  an entry for `foo.c` and no skip, and the second gives nothing and is
  skipped as an unterminated quote.
- **Given** this input, starting in `/build`,

  ```sh
  { cd sub; gcc -c a.c; }
  gcc -c b.c
  ```

  **when** the mode parses it, **then** the braces give no entry and
  both compilations have directory `/build/sub`. An input that ends with
  a `{` still open warns that the `{` opened on that line is never
  closed, does not count it as a skipped line, and still keeps the
  commands inside the group.
- **Given** the line `gcc -c a.c; echo a; }` with no open group,
  **when** the mode parses it, **then** `a.c` gives an entry and the line
  is skipped as unbalanced braces from the `}` on.
- **Given** the lines `{ gcc -c a.c` and `(x); }`, **when** the mode
  parses them, **then** the second line is skipped whole, and its `}`
  still closes the group, so no unclosed group is reported.
- **Given** this input, starting in `/build`,

  ```sh
  cd sub
  gcc -c a.c
  cd -
  gcc -c b.c
  ```

  **when** the mode parses it, **then** neither `cd` line gives an
  entry, `a.c` has directory `/build/sub`, and `b.c` has `/build`.
- **Given** a recursive-make log with `Entering directory` and
  `Leaving directory` markers around compiler lines without `cd`,
  **when** the mode parses it, **then** each entry's directory is the
  one in effect at that line.
- **Given** this input, starting in `/build`,

  ```text
  cd /other
  make: Entering directory '/sub'
  make: Leaving directory '/sub'
  gcc -c a.c
  ```

  **when** the mode parses it, **then** `a.c` has directory `/other`.
- **Given** this input, starting in `/build`,

  ```sh
  pushd /build/sub
  gcc -c a.c
  popd
  gcc -c b.c
  ```

  **when** the mode parses it, **then** neither `pushd` nor `popd` gives
  an entry, `a.c` has directory `/build/sub`, and `b.c` has `/build`.
- **Given** this input, starting in `/build`: `cd /a`, `pushd /b`,
  `cd -`, `gcc -c x.c`, **when** the mode parses it, **then** `x.c` has
  directory `/build`, because `pushd` leaves the previous directory
  alone.
- **Given** `popd` as the first command, starting in `/build`, then
  `gcc -c a.c`, **when** the mode parses them, **then** `a.c` has
  directory `/build`.
- **Given** a bare `pushd` and then `gcc -c a.c`, **when** the mode
  parses them, **then** the `pushd` is skipped and `a.c` is skipped as
  an unknown directory.
- **Given** `cd -` as the first command, then `gcc -c a.c`, **when** the
  mode parses them, **then** the `cd` line is skipped, and `a.c` is
  skipped as an unknown directory.
- **Given** `cd $X` with `X` never set, then `gcc -c a.c`, **when** the
  mode parses them, **then** both lines are skipped, the second as an
  unknown directory. If `cd /abs` and `gcc -c b.c` follow, `b.c` gives
  an entry with directory `/abs`.
- **Given** a bare `cd`, then `cd sub`, then `gcc -c a.c`, **when** the
  mode parses them, **then** all three are skipped, and a make marker
  with an absolute path after them makes the next compiler line give an
  entry again.
- **Given** a bare `cd`, then `pushd /x`, `popd`, `gcc -c a.c`, **when**
  the mode parses them, **then** `a.c` is skipped as an unknown
  directory, because `popd` restores the unknown one.
- **Given** the lines `{ echo $X`, `echo $Y` and `gcc -c a.c`, **when**
  the mode parses them, **then** lines 1 and 2 are each reported once as
  skips, `a.c` gives an entry, and a warning says the `{` opened on
  line 1 is never closed. The summary counts two skipped lines.
- **Given** the lines `gcc -c a.c; echo $(date); gcc -c b.c`, **when** the
  mode parses them, **then** `a.c` and `b.c` give entries and the line
  is reported once, as a skipped command substitution.
- **Given** the line `gcc -c a.c; for f in *.c; do gcc -c $f; done`,
  **when** the mode parses it, **then** `a.c` gives an entry, and the
  line is skipped from the `for` on.
- **Given** the line `gcc -c a.c; cat <<EOF`, **when** the mode parses
  it, **then** `a.c` gives an entry and the here-document is skipped.
- **Given** the lines `echo "x` and `gcc -c fake.c; echo y"`, **when** the
  mode parses them, **then** neither gives an entry, and both lines are
  skipped.
- **Given** the line `gcc -c a.c; (cd x; gcc -c b.c)`, **when** the mode
  parses it, **then** nothing on it gives an entry.
- **Given** the lines `f() {` and `gcc -c a.c` and `}`, **when** the mode
  parses them, **then** the first line is skipped as a function
  definition, as the `function` keyword form is.
- **Given** `OUT=/o`, then `gcc -c a.c -o $OUT/a.o` and
  `gcc -c a.c -o ${OUT}/b.o`, **when** the mode parses them, **then** the
  assignment line gives no entry, and the two entries have output
  arguments `/o/a.o` and `/o/b.o`.
- **Given** `gcc -c a.c -o $OUT/a.o` with `OUT` never set in the input,
  while Bear's own environment has `OUT`, **when** the mode parses it,
  **then** the line is skipped and the entry is not written.
- **Given** `A=$UNSET` then `B=$A`, then `gcc -c $B.c`, **when** the mode
  parses them, **then** the `gcc` line is skipped. The same holds when
  the value is `$(date)`.
- **Given** `false && CC=gcc`, then `$CC -c a.c`, **when** the mode
  parses them, **then** `$CC -c a.c` is skipped. The same holds for `||`
  and `|` before the assignment, `&` and `|` after it, an assignment
  inside a brace group, and an `&&` at the end of the line before.
- **Given** `FLAGS='-O2 -g'`, then `gcc $FLAGS -c a.c` and
  `gcc "$FLAGS" -c a.c`, **when** the mode parses them, **then** the
  first entry has the arguments `-O2` and `-g` as two words, and the
  second has `-O2 -g` as one.
- **Given** `D='a b'`, then `gcc -I$D/inc -c a.c`, **when** the mode
  parses them, **then** the `gcc` line is skipped. The same holds for an
  unquoted `$G` whose value is `*.c`, and not for `"$G"`.
- **Given** `IFS=:`, `FLAGS=-O2`, then `gcc $FLAGS -c a.c`, **when** the
  mode parses them, **then** the `gcc` line is skipped.
- **Given** `CC=gcc` then `CC=clang $CC -c a.c`, **when** the mode parses
  them, **then** the entry's compiler is `gcc`. The next line `$CC -c b.c`
  also gives `gcc`, because a leading assignment applies to its own
  command only. **Given** `a=1 b=$a gcc -c a.c`, **then** the command's
  environment holds `a=1` and `b=1`.
- **Given** `CC=gcc` and then one of `unset CC`, `read CC`,
  `export CC=cc`, `readonly CC=cc`, `local CC=cc`, then `$CC -c a.c`,
  **when** the mode parses them, **then** the last line is skipped. The
  same holds after `. ./env.sh`, `source env.sh`, `eval "..."` and
  `unset $X`, for any name.
- **Given** `CC=gcc`, then `declare CC=clang` (or `typeset CC=clang`),
  then `$CC -c a.c`, **when** the mode parses them, **then** the last
  line is skipped.
- **Given** `CC=gcc`, then `command export CC=x`, then `$CC -c a.c`,
  **when** the mode parses them, **then** the last line is skipped. The
  same holds after a line that starts with `printf -v`, `getopts`,
  `let`, `mapfile`, `readarray` or `builtin`.
- **Given** `CC=gcc`, then a skipped line such as
  `for CC in a b; do :; done`, then `$CC -c a.c`, **when** the mode
  parses them, **then** the last line is skipped. The same holds after a
  make marker, a `pushd` or a `popd`, and after a function definition for
  the rest of the input.

### Skip reporting

- Each skipped line is reported on standard error as a warning, with its
  line number and reason. A line with several skips is reported once. When any line is skipped, a summary warning
  counts the commands parsed and the lines skipped. Warnings are shown
  by default; levels are owned by
  [`cli-diagnostic-format`](cli-diagnostic-format.md).
- **Given** `gcc -c foo.c` followed by `for f in *.c; do gcc -c $f; done`,
  **when** the mode runs, **then** standard error carries the skip
  warning and a summary of one command parsed and one line skipped. The
  `for` line counts once, not once per command inside it.
- **Given** input with nothing skipped, **when** the mode runs, **then**
  it prints no warning about the input. Its summary is at info level,
  shown only when the user opts in. The warning for a database with no
  entry is owned by `output-json-compilation-database`.
- **Given** empty input, **when** the mode runs, **then** it prints a
  warning that no commands were found.
- **Given** real `make -n` output from the zlib fixture, **when** the
  user pipes it to the mode, **then** `compile_commands.json` is written
  at the default destination and covers every compiler call in the
  text, the non-compiler lines (`ar`, `mv`, `mkdir`, `ln`) give no
  entries and no diagnostics, and the lines outside the subset
  (subshells, substitutions) are reported as skips but are not fatal.
- **Given** input in which every line is skipped, **when** the mode
  runs, **then** it reports each line and the run fails. The exit code
  is owned by [`cli-exit-codes`](cli-exit-codes.md).

## Known limitations

These hold however good the parser is, because they come from the
dry-run text itself. The man page must state them too.

- Dry-run output can leave out commands. Recursive make may not pass
  the dry-run flag on. A compile is missing when its source list comes
  from `$(shell ...)` or `$(wildcard ...)` over files that are not built
  yet. The compile of a generated source that the makefile names is
  printed, although the file does not exist yet. `$(shell ...)`
  evaluated at parse time can differ from a real build.
- The build system must support a dry run and print real commands in
  it. Silent rules, custom launchers, and response files lower fidelity.
- The rebuilt execution context is approximate. The environment and the
  `PATH` used to resolve bare names are the mode's own at parse time and
  may differ from the real build's. A log from another machine implies a
  foreign environment and `PATH` that the mode cannot rebuild, even when
  the caller sets the working directory. Declaring the input as coming
  from another machine keeps the mode's own environment out of the
  entries, but does not rebuild the real one
  (`cli-input-from-another-machine`).
- A `cd` or `pushd` inside a skipped line (`if x; then cd a; fi`) is not
  seen, so the directory after it may be wrong.
- A log without make markers that has one `cd` Bear cannot follow gives
  no entries after it until an absolute `cd`. The warnings name the
  reason.
- `popd` with nothing saved goes to the start directory, where `bash`
  would stay.
- Variables are tracked across the whole input and are not scoped to
  functions or subshells, and at most 1024 names are kept. A name over
  the cap becomes unknown.
- Input is POSIX `sh` text only. Other shells and Windows `cmd` are out
  of scope. A saved full-build log works only as far as its lines are
  `sh` commands. Interleaved compiler output is skipped like any other
  unsupported line.
- Entries come from the text, but the output filters still see the
  parsing machine's file system (`output-missing-source-filter`).
  Declaring the input as coming from another machine stops that
  (`cli-input-from-another-machine`).

## Rationale

- [parse sh: a quarantined, best-effort parser whose only product is the database](../rationale/parse-sh-producer.md)
- [A single streaming tokenizer for parse-sh](../rationale/parse-sh-single-tokenizer.md)
- [A skip never reaches back, and an unknown directory skips commands](../rationale/skips-never-reach-back.md)
- [Resolve simple shell variables, best effort](../rationale/shell-variables-best-effort.md)
- [parse-sh is a chain of small layers, and make markers become pushd and popd](../rationale/parse-layers-and-make-markers.md)
- [Read a tracer's log with `bear parse <FORMAT>` instead of adding ptrace](../rationale/log-parsers-instead-of-ptrace.md)
