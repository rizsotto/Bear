# Source filter: the deepest path wins

## Context

Bear can keep or drop source files by path, name or pattern. The
original feature request ([#261](https://github.com/rizsotto/Bear/issues/261))
raised the question of precedence: when a file matches several rules
with conflicting actions, which one decides?

Three policies were on the table:

- **Ordered, last match wins.** Rules are read top to bottom and the
  last match sets the action.
- **Fixed levels.** Include, then exclude, then exception.
- **Deepest path wins.** The most specific path rule that contains the
  file decides.

## Decision

Paths decide first. Of the include and exclude paths that contain the
file, the one with the most components wins. With no such path, the file
is kept only when the include list is empty. Patterns and bare names
in the exclude list then drop a kept file, and nothing brings it back.

## Consequences

The result does not depend on the order of the rules. The example
`include: [src, src/test/integration]`, `exclude: [src/test]` needs no
ordering care, and it works at any depth.

Ordered last-match was rejected. Reordering the list changes the result,
and `--set` replaces a whole list, so a one-off rule has no place in the
order. gitignore and rsync work this way and trip their users often.

Fixed levels were rejected for their depth limit. Deepest-wins has none.

Known limit: a pattern or a bare name cannot be re-included. `moc_*.cpp`
drops every match, also under a deeper included path. This is fine for
generated files.

Matching is lexical: paths are folded by text, case-sensitive, and
symlinks are not resolved. A rule must use the same path format the
entries are written in ([output-path-format](../requirements/output-path-format.md)).

## References

- [output-source-filter](../requirements/output-source-filter.md), the requirement this supports
- [#261](https://github.com/rizsotto/Bear/issues/261), the feature request
- [cli-and-config-design](cli-and-config-design.md), the 5.0 design, which replaces the ordered rule
- [generated-file-filter-globs](generated-file-filter-globs.md), the patterns that run after the path decision
