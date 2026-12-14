---
title: Wrapper-based command interception
status: implemented
---

## Intent

With the wrapper mechanism, Bear puts wrapper executables, named after
the compilers, in a wrapper directory first on PATH, and points the
compiler program variables at them. The build runs the wrapper instead
of the real compiler. The wrapper reports the execution to Bear and runs
the real compiler. The user gets a compilation database without changing
the build system. Which mechanism runs is owned by
`interception-mechanism-selection`, and so is the promise that
interception leaves the build's output alone. How a report reaches Bear
is owned by `interception-report-channel`.

The compiler program variables are the variables that name a program.
From make's implicit variables: `CC`, `CXX`, `CPP`, `FC`, `AR`, `AS`,
`M2C`, `PC`, `LEX`, `YACC`, `LINT`. From CMake's language variables:
`CUDACXX`, `CUDAHOSTCXX`, `HIPCXX`, `HIPHOSTCXX`, `ISPC`, `OBJC`,
`OBJCXX`, `RC`, `SWIFTC`, `SYCLCXX`, and the assembler variables `ASM`,
`ASM_NASM`, `ASM_MASM`, `ASM_MARMASM`, `ASM_POASM`, `ASM-ATT`.

## Acceptance criteria

- **Given** a build that runs `cc -c test.c`, **when** Bear finishes,
  **then** the database holds one entry for `test.c`, and the entry
  names the real compiler by its absolute path, never the wrapper path.
- **Given** a wrapped compiler that runs another wrapped compiler by its
  bare name, **when** the build runs, **then** the wrapper directory is
  still first on PATH for that process, and the inner call is
  intercepted too.
- **Given** `CC=gcc` (a bare name) or `CC=/usr/bin/gcc` (an absolute
  path), **when** the build runs, **then** Bear resolves the bare name
  via PATH to `/usr/bin/gcc`, wraps `gcc` in both cases, and the entry
  names `/usr/bin/gcc` as the compiler. Values that carry flags are
  owned by `interception-cc-command-line`.
- **Given** `CFLAGS` set in the build environment, **when** the build
  runs, **then** the build sees it unchanged.
- **Given** `RUSTC`, `RUSTC_WRAPPER`, or `CARGO` set in the build
  environment, **when** the build runs, **then** the build sees the
  value unchanged and Bear wraps no program for it.
- **Given** any configuration, **when** Bear starts, **then** it scans
  PATH and wraps every program it recognizes by its built-in names. No
  setting turns the scan off. Which names it recognizes,
  cross-compilation prefixes included, is owned by
  `recognition-compiler-names`.
- **Given** a hint that names an existing program by path, **when**
  Bear starts, **then** that program is wrapped under its file name, and
  the wrapper runs that path. **Given** a hint path that does not exist,
  **when** Bear starts, **then** it wraps nothing for it and the build
  runs.
- **Given** a hint that names a program by name, **when** Bear starts,
  **then** the first program with that name on PATH is wrapped.
- **Given** a hint with a name pattern, **when** Bear starts, **then**
  it wraps nothing beyond the scan, and a pattern that matches every
  name does not wrap the shell.
- **Given** a list of extra programs to wrap, by name or by absolute
  path, **when** Bear starts, **then** each one it finds is wrapped in
  addition to the rest. Nothing in the configuration removes a program
  from the set. An item Bear does not find is skipped quietly.
- **Given** one hint for an unusual compiler by path (issue #460) and a
  build that runs both that compiler and `cc` by bare name, **when**
  Bear finishes, **then** both calls have entries.
- **Given** a compiler named in a compiler program variable, **when**
  Bear starts, **then** it is wrapped, and the build sees the wrapper in
  that variable.
- **Given** a program named in a compiler program variable and a
  requested path (a hint path or an extra absolute path) to a different
  program with the same file name, **when** Bear starts, **then** the
  program from the variable is wrapped, and Bear warns that the path was
  not wrapped. A requested name that is already wrapped gets no warning.
- **Given** a build that runs `/opt/custom/bin/mycc -c test.c` directly,
  with `mycc` not named in a compiler program variable and not named by a
  hint or the extra list, **when** Bear finishes, **then** that invocation
  is not intercepted.
- **Given** a build under Bear, **when** the build runs, **then** the
  wrapper directory `.bear/` exists in the working directory, and
  **when** Bear exits, **then** it is removed and no wrapper artifacts
  remain.
- **Given** two Bear runs in the same working directory, **when** each
  runs its build, **then** each uses the same wrapper directory path.
- **Given** one Bear invocation that runs `./configure` and then `make`
  (`sh -c './configure && make'`), **when** `./configure` records a
  path into the wrapper directory, **then** that path stays valid for
  `make`.
- **Given** a Windows build with `CC=cl` (no `.exe` extension), **when**
  the build compiles `test.c`, **then** the wrapper directory holds
  exactly one wrapper for `cl`, which `cl`, `cl.exe`, and `CL.EXE` all
  match, and the entry names the real `cl.exe` by absolute path.

## Non-functional constraints

- Platform: works on all supported platforms (Linux, macOS, FreeBSD,
  Windows).
- Bear finds the wrapper binary at run time, not at a path fixed when
  Bear was built (issue #668).

## Known limitations

**Only wrapped compilers are intercepted**: the wrapper mechanism sees
only the compilers it wrapped at startup, and only when the build finds
them through PATH or a compiler program variable. A compiler that is
not on PATH, not in a compiler program variable, and not named by a hint
or the extra list is not intercepted. A compiler the build puts on PATH
after Bear starts needs the extra list.

**Unrecognized compiler names** (issue #561): a compiler whose name
Bear does not recognize is skipped by the PATH scan. It is wrapped only
when a compiler program variable, a hint, or the extra list names it.

**PATH ordering conflicts** (issue #445): the wrapper directory must be
first in PATH. A masquerade directory such as ccache's can conflict
with it. Resolving past masquerade links is owned by
`interception-wrapper-masquerade`.

**Wrapper directory lifetime** (issue #654): Bear removes the wrapper
directory when it exits. If the configure step runs under Bear and a
later build step runs without Bear, a path recorded into the directory
(for example as the compiler path) no longer exists, and the build
fails with "No such file or directory". Running every step that uses
the recorded path under Bear avoids this.

## Rationale

- [Wrapper mechanism rewrites program variables only](../rationale/env-vars-rewritten-by-wrapper.md)
- [Wrapper mechanism: hard links, deterministic directory, resolve-at-startup](../rationale/wrapper-mode-design-decisions.md)
