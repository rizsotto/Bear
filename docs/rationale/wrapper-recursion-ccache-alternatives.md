# Wrapper recursion: why filter Bear's lookup PATH, not the alternatives

## Context

With the wrapper mechanism, a compiler env var or PATH discovery can resolve to a
masquerade launcher (ccache, distcc, icecc, ...) rather than the real
compiler. If Bear records that path, the build loops the launcher into
itself. Several fixes were considered before settling on "resolve past
the masquerade dir and record the real compiler".

How the loop arises: tools that masquerade as a compiler (ccache,
distcc, icecream, colorgcc, buildcache) install a directory of symlinks named after real
compilers and prepend it to PATH; a bare `gcc` then resolves to the
launcher, which looks up the real compiler further along PATH (skipping
its own symlinks) and forwards the call. Bear's wrapper mechanism prepends
its own directory of compiler-named links to PATH as well. A launcher
that recognises itself only by symlink comparison cannot tell Bear's
link from a real compiler, selects it as the "real" `gcc`, and the two
forward to each other without end. distcc avoids that specific loop by
stripping every PATH entry up to and including its own directory, but
that also drops Bear's directory, silently breaking nested
interception.

Options considered:

- **Set `CCACHE_COMPILER` in the wrapper's child environment** (the
  original proposal). Rejected: the path the wrapper knows IS the ccache
  symlink (that is what `which gcc` returned at setup), and
  `CCACHE_COMPILER` pointing at a symlink-to-ccache makes ccache recurse
  into itself. Empirically verified on Fedora:
  `CCACHE_COMPILER=/usr/lib64/ccache/gcc ccache gcc -c foo.c` hangs and
  must be killed; `CCACHE_COMPILER=/usr/bin/gcc` works. Fixing it would
  require resolving past ccache to get the real path anyway, which is
  what the chosen fix does, making `CCACHE_COMPILER` redundant. It is
  also ccache-specific and would not help icecc or distcc.
- **`CCACHE_PATH` set to PATH minus `.bear/`.** Rejected: ccache-specific
  (no equivalent for other launchers), still requires enumerating a safe
  PATH, and does not address Bear's config pointing at the wrong
  executable.
- **Removing masquerade directories from the child's PATH.** Rejected as
  heavy-handed: a masquerade dir might also hold binaries that do not
  loop (some installs put `distcc` itself there); stripping it globally
  would break those.
- **Filter Bear's own lookup PATH.** Chosen: the narrowest intervention.

## Decision

Filter Bear's own lookup PATH so resolution lands on the real compiler
past any masquerade directory, and record that path. Do not touch the
child's PATH or set ccache-specific variables.

## Consequences

Detecting a masquerade launcher by resolving the symlink of the
discovered path, rather than matching a list of known directory
locations, covers distribution-local masquerade setups automatically:
any installer that symlinks compiler names to a launcher binary is
caught, with no per-distro path table to maintain. The cost is missing
a masquerade installed as a shell script or hard copy, which no major
distro ships.

The set of launcher names is fixed, and no subprocess is spawned to
identify a launcher. Detection stays a cheap filesystem check that runs
nothing untrusted. The cost is missing uncommon or locally built
launchers.

While Bear observes a build, the wrapped compilers bypass the
masquerade launcher, so ccache and its kin do not run for them. That is
intended: Bear observes the build, it does not speed it up.

## References

- [interception-wrapper-recursion](../requirements/interception-wrapper-recursion.md), the requirement this supports
- [interception-wrapper-mechanism](../requirements/interception-wrapper-mechanism.md), a related requirement
- [#445](https://github.com/rizsotto/Bear/issues/445), the original PATH-ordering report
- [#686](https://github.com/rizsotto/Bear/issues/686), bare-name CC resolution
- [ccache 4.x manual](https://ccache.dev/manual/4.10.2.html), the `CCACHE_COMPILER` and `CCACHE_PATH` settings
- [icecream](https://github.com/icecc/icecream), its masquerade setup
