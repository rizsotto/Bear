# Glossary

The words Bear uses, and the words not to use instead. Each term has a
scope:

- **everywhere**: code, compiler definitions, configuration, and every
  document.
- **spec prose**: the text of requirement and rationale entries. The man
  page and the configuration keep their own words, and those words may
  be quoted.

Existing requirement IDs and titles that use an old term are renamed in
their area sweep, not ad hoc.

## Terms

- **Launcher** (everywhere): a tool that takes the compiler command as
  its own arguments (ccache, distcc, sccache, icecc). Bear drops it from
  the entry. Why:
  [launchers-and-compiler-wrappers](rationale/launchers-and-compiler-wrappers.md).
- **Compiler wrapper** (everywhere): a tool that is itself the compiler
  command and hides the real compiler (`mpicc`, the HPE Cray `CC`). Bear
  records it as invoked.
- **Masquerade** (everywhere): a launcher invoked through a
  compiler-named symlink (`/usr/lib/ccache/gcc`). It is still a
  launcher, but Bear does not drop it: it records the path it observed,
  as for a compiler wrapper. The wrapper mechanism records the real
  compiler behind it instead
  ([interception-wrapper-masquerade](requirements/interception-wrapper-masquerade.md)).
- **Hint** (everywhere): an item in the configuration that tells Bear
  a program's compiler family. It matches by name, name pattern or path.
- **Wrapper mechanism** (everywhere): Bear's own interception; its
  program is `bear-wrapper`. Not: just "wrapper" where it could be read
  as a compiler wrapper or a masquerade.
- **Interception mechanism** (spec prose): the preload mechanism or the
  wrapper mechanism
  ([interception-preload-mechanism](requirements/interception-preload-mechanism.md),
  [interception-wrapper-mechanism](requirements/interception-wrapper-mechanism.md)).
  Not: "preload mode", "wrapper mode", "interception mode", even where
  the man page and the configuration say "mode".
- **Run mode** (spec prose): combined mode, intercept mode, rewrite
  mode, parse mode, check mode, explain mode, named as in
  `man/bear.1.md`. Parse mode takes a log format; parse-sh mode is parse
  mode with the shell text format. Not: "semantic mode", the older name
  of rewrite mode.
- **Appending** (spec prose): a behavior, as in "when appending"
  ([output-append](requirements/output-append.md)). Not: "append mode".
