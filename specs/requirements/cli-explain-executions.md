---
title: Explain how Bear read each execution
status: accepted
---

## Intent

A user sees a file missing from the database, or an entry with flags
they did not expect, and wants to know why. Or a maintainer wants to
reproduce a bug report. Explain mode answers "how did Bear read this
execution, and what happened to it?" for each execution in its input.

It reads the same input as rewrite mode: an events file or a
compilation database. It reads each execution in the context the input
recorded (working directory, environment, `PATH`), since that context
changes the answer: which compiler `cc` is, the flags that come from
the environment, relative sources and response files. A shorthand
builds one execution from a command line in the current directory and
environment.

Explain mode is for diagnosis. It writes no database and does not judge
a whole database; that is check mode
([`cli-check-database`](cli-check-database.md)).

The same mode also prints the list of compilers Bear recognizes.

## Acceptance criteria

### Input

- Explain mode reads its input as rewrite mode does: an events file or
  a compilation database, told apart by content, from standard input
  unless a file is named
  ([`input-compilation-database`](input-compilation-database.md),
  [`input-events-format`](input-events-format.md)).
- **Given** a command line after the end-of-options separator, **when**
  explain mode runs, **then** it explains that one execution, with the
  current directory as its working directory and Bear's own environment
  as its environment. No input is read.
- Explain mode reads the configuration file as other modes do
  ([`cli-configuration-file`](cli-configuration-file.md)). Its hints
  and rules shape the explanation as they shape a rewrite.
- Explain mode accepts the option for input from another machine
  ([`cli-input-from-another-machine`](cli-input-from-another-machine.md)).
  With it, no program is run to identify a compiler, and no source is
  checked for existence.

### What each execution shows

One block per execution, in input order. Each block holds:

- The program, and how Bear recognized it: the family, and whether a
  configured hint matched (naming the hint), a probe identified it
  (naming the probe), or the name alone did. A program that is not a
  compiler says so.
- The launcher Bear dropped, if any
  ([`recognition-compiler-launchers`](recognition-compiler-launchers.md)).
- The compiler passes the call runs.
- Each argument with its role, the passes it affects, and the source or
  response file it came from. A source shows the passes that run on it.
- The flags taken from the environment and the variable each came from
  ([`output-env-derived-flags`](output-env-derived-flags.md)).
- The outcome: the entry or entries written, or the rule that dropped
  each one, or that the execution is not a compiler call.

Criteria:

- **Given** an events file with one `cc -c src/a.c -o a.o` execution in
  which `cc` was identified as GCC by its version probe, **when**
  explain mode reads it, **then** the block names the family, says the
  probe identified it, and that the probe of a bare name used the
  `PATH` of this run, not the build's, and ends with the
  entry for `src/a.c`.
- **Given** a configured hint that names a family for `my-gcc.sh` and
  an execution of `my-gcc.sh -c a.c`, **when** explain mode reads it,
  **then** the block names that hint as the reason for the family.
- **Given** an execution with `CPATH=/opt/inc` in its recorded
  environment, **when** explain mode reads it with environment-derived
  flags on, **then** the block shows the include flag for `/opt/inc`
  and names `CPATH` as its source.
- **Given** an execution whose source a source exclude rule drops,
  **when** explain mode reads it, **then** the outcome names the
  configuration key and the rule value that dropped it, in the same
  wording as a check finding
  ([`cli-check-database`](cli-check-database.md)).
- **Given** an execution of `ls -l`, **when** explain mode reads it,
  **then** its block says it is not a compiler call.
- **Given** a compilation database entry, **when** explain mode reads
  it, **then** its block says the environment is not recorded.
- **Given** a database entry with the arguments `ccache gcc -c a.c`,
  **when** explain mode reads it, **then** its block names `ccache` as
  the launcher dropped and `gcc` as the compiler.
- **Given** an execution that compiles two sources, **when** explain
  mode reads it, **then** the outcome lists one entry per source.

- Only the stages that judge one execution on its own take part in the
  outcome. Duplicate detection and the missing-source check do not
  run, and the output says so. Merging an existing database does not
  apply, since explain mode writes none.

### Output

- The explanation goes to standard output. Diagnostics go to standard
  error ([`cli-diagnostic-format`](cli-diagnostic-format.md)).
- Two forms: text for people, and JSON on request. The JSON form is the
  stable contract; the text form may change between releases.

- The JSON shape (field names, nesting) is settled with users before
  the release that ships explain mode. Until then this file does not
  fix it.

### The compiler list

- **Given** a request for the list of compilers Bear recognizes, **when**
  explain mode runs, **then** it prints one row per recognized
  compiler and launcher, with a description, and for each compiler the
  family name a configuration uses to select it. Which names are
  recognized is owned by
  [`recognition-compiler-names`](recognition-compiler-names.md).
- The list reads no configuration file. Naming one, or giving a one-off
  override, is a malformed command line
  ([`cli-configuration-file`](cli-configuration-file.md)).
- The older name of rewrite mode lists the same compilers
  ([`cli-command-aliases`](cli-command-aliases.md)).

### Exit code

- **Given** an input Bear can read, **when** explain mode runs, **then**
  it exits `0`, whatever the outcome of each execution. The exit code
  contract is owned by [`cli-exit-codes`](cli-exit-codes.md).

## Rationale

- [Explain reads the recorded context](../rationale/explain-reads-the-recorded-context.md)
- [A verb per product](../rationale/cli-and-config-design.md)
