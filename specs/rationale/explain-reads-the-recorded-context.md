# Explain reads the recorded context

## Context

Bug reports about a missing or odd entry are hard to answer without
the build. The answer depends on more than the command line: the
working directory, the environment (`CPATH` and the like), and `PATH`,
which decides what `cc` is when Bear probes it. A tool that takes only
a command line answers a different question from the one the build
asked.

Options considered:

- Explain a command line typed by the user, in the current directory
  and environment. Kept only as a shorthand: handy to try a flag table
  or a pasted command, but its context is not the build's.
- Read the same input as rewrite mode (events or a database) and
  explain each execution in its recorded context. Chosen: an events
  file holds the build's context, and a database entry says plainly
  that its environment is not recorded.
- A flag to pick which executions to explain. Rejected: `jq` already
  selects lines of an events file; Bear keeps one way to select.
- Fold it into check mode. Rejected: check judges a whole database and
  exits `3`; explain shows single executions and always exits `0`
  when it can read its input. Different products, different verbs.

The JSON form is the contract, since scripts and bug templates will
read it; the text form is for people and may change.

## Decision

Explain mode reads events or a database, from standard input by
default, and explains each execution in the context it recorded. A
command line after the separator is a shorthand for one execution in
the current context.

## Consequences

- The bug-report recipe is: intercept, select with `jq`, explain.
- The compiler list moves here from the older rewrite name, since a
  list of what Bear recognizes is an explanation, not a rewrite.
- The JSON shape needs user feedback before it is frozen.

## References

- [cli-explain-executions](../requirements/cli-explain-executions.md), the requirement this supports
- [cli-and-config-design](cli-and-config-design.md), a verb per product
