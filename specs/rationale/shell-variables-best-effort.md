# Resolve simple shell variables, best effort

## Context

Build logs often set a variable and use it a few lines later: `CC=gcc`
then `$CC -c a.c`, or `OUT=/o` then `-o $OUT/a.o`. parse-sh skipped every
`$NAME`, so such logs gave nothing.

Resolving a name is easy when the shell ran straight through. It is wrong
when it did not: an assignment after `&&` may not have run, a pipe runs
its parts in child shells, `for CC in a b` changes the name, and `read`,
`eval` and `.` can set anything. A wrong value gives a wrong entry, and
the contract is never to write one from a guess.

Options:

- Fall back to Bear's own environment for a name the log did not set.
  Rejected: it is the environment of the machine that runs Bear, which
  may not be the machine that ran the build. It would give an entry that
  looks right and is not.
- Expand fully, with defaults (`${X:-y}`), positional parameters,
  arithmetic and word splitting for every case. Rejected: that is a
  shell. The subset must stay small and auditable
  ([parse-sh-single-tokenizer](parse-sh-single-tokenizer.md)).
- Resolve `$NAME` and `${NAME}` only when the value is fully known, and
  forget a name whenever Bear cannot be sure. Chosen. The default on any
  doubt is to forget and skip the command, never to keep.

## Decision

Bear keeps a table of names to text, filled by assignment lines. A name
is stored only when every part of its value is known. It is removed when
an assignment may not have run, when a builtin may change it, and when
anything it cannot see may have changed it (a skipped line, a make
directory change, a function definition). Unquoted whole-word values
split on whitespace, as the shell does, and any case Bear cannot split
with confidence skips the command.

## Consequences

- Common logs with a variable set and used a few lines later now give
  entries.
- Bear forgets more than a shell would. For example, `export CC=gcc` is
  treated as "forget CC", since the command alone does not say whether it
  ran. This is strict, and it never guesses.
- The table is capped, so memory stays flat on a long log.
- Other `${...}` forms, positional parameters and `$@` stay skipped.
- Revisit if logs show a common pattern that the rules forget too early.

## References

- [input-shell-text](../requirements/input-shell-text.md), the contract
- [parse-sh-producer](parse-sh-producer.md), why parse-sh stays a small subset
- [skips-never-reach-back](skips-never-reach-back.md), the skip scopes a failed lookup uses
