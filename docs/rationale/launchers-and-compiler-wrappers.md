# Launchers and compiler wrappers are named apart

## Context

Two kinds of tool sit in front of a compiler, and Bear records them
differently:

- A launcher takes the compiler command as its own arguments, as in
  `ccache gcc -c a.c`. Bear drops it, and the entry records `gcc -c a.c`.
  ccache, distcc, sccache and icecc are launchers.
- A compiler wrapper is itself the compiler command and hides the real
  compiler, as in `mpicc -c a.c` or the HPE Cray `CC`. Bear records it
  as invoked.

Bear also has its own wrapper mechanism: `bear-wrapper` stands in for a
compiler on `PATH`, reports the call, and runs the real compiler.

The tools do not settle the naming. sccache, icecream and distcc's man
page call themselves wrappers; ccache calls itself a compiler cache with
a prefix and a masquerade mode. Build systems do have a term: CMake puts
ccache and distcc in `CMAKE_<LANG>_COMPILER_LAUNCHER`, "a compiler
launching tool".

Options considered:

- Call all three "wrapper". Rejected: the two kinds have opposite
  contracts, so every sentence about one needs a qualifier to stay true
  of the other ("Bear drops compiler wrappers" is false for `mpicc`).
  It also puts a third meaning on the word Bear uses for its own
  interception, in config (`intercept.mode: wrapper`), logs and code.
- A new word of our own. Rejected: users meet "launcher" in CMake, and
  a word they already know needs no explanation.

## Decision

A tool that takes the compiler command as its arguments is a launcher.
A tool that is the compiler command is a compiler wrapper. Bear's own
interception is the wrapper mechanism, or `bear-wrapper` for the
program. Code, compiler definitions and documentation use these words
and no others for these things. The `as` setting of a configured
compiler names no launcher
([compiler-family-definition](compiler-family-definition.md)).

## Consequences

Each contract can be stated without a qualifier: launchers are dropped,
compiler wrappers are recorded as invoked.

External names stay as they are: the tools' own documentation and
CMake's property are quoted as written.

## References

- [recognition-compiler-launchers](../requirements/recognition-compiler-launchers.md), the launcher contract
- [recognition-compiler-names](../requirements/recognition-compiler-names.md), the compiler wrapper contract
- [mpi-wrappers-as-compilers](mpi-wrappers-as-compilers.md), why a compiler wrapper is recorded as invoked
- [CMake `<LANG>_COMPILER_LAUNCHER`](https://cmake.org/cmake/help/latest/prop_tgt/LANG_COMPILER_LAUNCHER.html)
- [ccache manual](https://ccache.dev/manual/latest.html), [sccache](https://github.com/mozilla/sccache), [icecream](https://github.com/icecc/icecream), [distcc man page](https://github.com/distcc/distcc/blob/master/man/distcc.1)
