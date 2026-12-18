# A skip never reaches back, and an unknown directory skips commands

## Context

parse-sh skips what it cannot read, loudly. The first rule was simple:
a skip makes its whole line skipped, commands before it included. In
`gcc -c a.c; echo $(date)` the compile was lost with the substitution.

That rule has a cost in the design. A skip found late in a line has to
undo commands already read, so some layer must hold a whole line of
commands before it passes any on. That breaks the plan of small streaming
layers, each holding only what it needs for its next item.

The rule also had a gap about directories. A `cd` that Bear could not
follow (`cd $X`, a bare `cd`, `cd -` with no previous directory) left the
old directory in place. Every later entry then got a directory that Bear
had no reason to trust.

Options for the skip scope:

- Keep the whole-line rule. Rejected: it forces a layer to buffer a
  line, and it throws away good commands for no gain in safety. The
  earlier command was read in full.
- Never reach back, with three scopes. Chosen. A command skip drops that
  command only. A skip from here on drops the command in progress and
  the rest of the line (a keyword, a here-document, an unbalanced brace,
  a function definition). A whole-line skip drops the line, and only the
  tokenizer issues it.

The whole-line scope stays for an unclosed quote and a subshell. Text
after an unclosed quote may be the end of an earlier line's quote
(`echo "x` then `gcc -c fake.c; echo y"`). Text in a subshell may never
run in the directory Bear tracks. The tokenizer already holds the tokens
of one line before it yields any, so it can yield the skip first. No
layer above holds anything.

Options for a directory Bear cannot follow:

- Keep the old directory. Rejected: it is a guess, and a wrong directory
  gives a wrong entry that looks right. Bare `cd` is the clear case, as
  `sh` goes to `$HOME`, not to where it was.
- Mark the directory unknown, and skip every command that would give an
  entry while it is unknown. Chosen. It follows the principle in
  [input-log-parsing](../requirements/input-log-parsing.md): never write
  an entry from a guess.

## Decision

A skip covers its command, or the rest of its line, or (for an unclosed
quote or a subshell) the whole line. It never reaches back. A directory
Bear cannot follow is unknown, and commands are skipped until an
absolute `cd`, a `pushd` to an absolute path (every make marker is one),
or a `popd` to a known directory makes it known.

## Consequences

- Layers above the tokenizer hold no line. Earlier good commands on a
  line are kept.
- A log with no make markers and one `cd $X` gives no entries after it
  until an absolute `cd`. That is the price of not guessing. The warnings
  name the reason, so the user can see why.
- A `cd` inside a skipped line is still not seen. That gap is unchanged.
- Revisit if real logs show the unknown directory skipping too much.

## References

- [input-shell-text](../requirements/input-shell-text.md), the contract
- [input-log-parsing](../requirements/input-log-parsing.md), the best-effort rule for every format
- [parse-layers-and-make-markers](parse-layers-and-make-markers.md), the layers this keeps small
