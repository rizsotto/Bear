# Generated-file filtering uses user-supplied globs

## Context

Users repeatedly ask to keep machine-generated sources - Qt `moc_*.cpp`,
protobuf `*.pb.cc`, and the output of other code generators - out of
`compile_commands.json`, so that clang-tidy and editor tooling run only over
hand-written code. Two shapes were considered:

1. Bear ships built-in knowledge of common generator outputs and filters them
   automatically. This is wrong the day a project uses a generator Bear has
   never heard of, and it silently drops files a user may want kept.
2. The user supplies filename patterns in configuration, next to the path
   rules.

Glob matching needs a dependency. The candidates were `glob` (rust-lang owned,
no transitive dependencies) and `globset` (faster, but pulls in
`regex-automata` and its dependencies). Bear's source filtering runs once per
entry over a set that is small relative to a whole build; matching speed is not
a bottleneck.

## Decision

User-supplied glob rules in the exclude list. Patterns exclude only, and they
run after the path decision, so a pattern drops a file the path rules kept
([source-filter-deepest-path-wins](source-filter-deepest-path-wins.md)). Use
the `glob` crate for its zero-transitive-dependency footprint, with `*` and `?`
stopping at a `/`, and `**` as a whole component crossing any depth. Split
base-name and full-path matching on whether the pattern contains a path
separator, following the gitignore convention so that users' intuition carries
over.

## Consequences

There is no out-of-the-box filtering: a user writes two lines of configuration
to exclude a generator's output. A pattern cannot be re-included under a
deeper included path. Revisit the `globset` choice only if profiling ever shows
glob matching to be a real cost.

## References

- [output-source-filter](../requirements/output-source-filter.md), the requirement this supports
- [source-filter-deepest-path-wins](source-filter-deepest-path-wins.md), the path rules that decide first
