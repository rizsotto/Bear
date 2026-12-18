# parse-sh is a chain of small layers, and make markers become pushd and popd

## Context

One parser held the tokens of a line, the directory stack, the make
markers and the command rules. It could not be tested in parts, and each
new rule had to fit around the others.

make prints `Entering directory 'X'` and `Leaving directory 'X'`. The
tokenizer used to read these and pass a marker token on. That put make
knowledge in the shell lexer, and the parser handled markers apart from
`cd`.

Options for the markers:

- Rewrite them to plain `cd X`. Rejected: for `Leaving`, the rewrite
  needs the directory to go back to, and that may come from a `cd` in the
  shell text that the make layer never sees.
- Pass the current make directory as context on every token. Rejected: it
  grows every item, and the directory logic is then split between make
  context and the `cd` logic.
- Rewrite `Entering` to `pushd 'X'` and `Leaving` to `popd`. Chosen. It
  is what the old marker code did, and the shell layers see one language.

## Decision

Both input formats are chains of iterator layers over one shared reader.
Each layer has its own item type, does one job and holds only what it
needs for its next item. For shell text, a make layer rewrites marker
lines to `pushd` and `popd` before the tokenizer. One later layer owns the
directory stack, for `cd`, `pushd` and `popd` alike.

## Consequences

- The shell layers know nothing about make. `pushd` and `popd` also work
  in logs from bash scripts, in the forms the contract lists.
- The make layer reads physical lines, before continuations join. A
  marker split across lines with a backslash is no longer a marker. Real
  make output has none.
- A relative `Entering` path is joined to the current directory.

## References

- [input-shell-text](../requirements/input-shell-text.md), the contract
- [parse-sh-single-tokenizer](parse-sh-single-tokenizer.md), why one tokenizer owns the lexical rules
- [skips-never-reach-back](skips-never-reach-back.md), why no layer holds a line
- [log-lines-read-lossily](log-lines-read-lossily.md), the shared reader
