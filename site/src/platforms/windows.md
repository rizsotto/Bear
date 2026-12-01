<!-- Diataxis type: how-to -->

# Bear on Windows

Run Bear on Windows the same way as elsewhere, `bear -- <build>`. Three
things differ: wrapper is the only interception method, two
configuration settings are errors here, and Bear sees fewer signals.

## What is different on Windows

- **Wrapper is the only interception method.** Windows has no
  `LD_PRELOAD`/`DYLD_INSERT_LIBRARIES` equivalent, so there is no
  preload library. Wrapper is the default, and setting
  [`intercept.mode`](../reference/configuration.md#intercept) to
  `preload` is an error before the build starts. [How Bear
  works](../understanding/how-it-works.md#two-ways-to-capture-a-real-build)
  explains the wrapper mechanism.
- **The `intercept.socket` section is an error.** Other systems report
  over a UNIX socket that this section configures. On Windows the
  wrapper reports over a TCP port on the loopback interface, which
  needs no setup. Any user on the same machine can connect to that port
  while the build runs, so on a shared machine the database can hold
  entries that other local users sent.
- **Only Ctrl-C and `SIGTERM` reach Bear.** Bear waits for the build
  and exits with the build's full exit code, or with `0xC000013A` when
  no build was running. See [exit status](../reference/exit-status.md).
- **The configuration file is searched in `%LOCALAPPDATA%` and
  `%APPDATA%`** after the current directory. See [where the file is
  found](../reference/configuration.md#where-the-file-is-found).

## A configuration that works on Windows

Every key outside `intercept.socket` works as on other systems, and
`intercept.mode` takes only `wrapper`. The compilers section matters
more here, because in wrapper mode it decides what gets wrapped. With
no entry other than `ignore` ones, Bear wraps every compiler it finds
on `PATH`. Name a compiler and Bear wraps only the compilers you list:

```yaml
schema: "4.2"
compilers:
  - path: C:/Program Files/LLVM/bin/clang-cl.exe
    as: clang_cl
```

The `as` values for MSVC-style compilers are `msvc` and `clang_cl`; see
[supported compilers](../reference/supported-compilers.md). MSVC's `CL`
and `_CL_` environment variables are folded into the recorded
arguments by default
([`format.arguments.from_environment`](../reference/configuration.md#formatarguments)).
Native Windows build tools such as MSBuild and `nmake` do not read
`CC`/`CXX` from the environment, so setting those does not route their
compiler calls through the wrapper.

## Build and install in MSYS2 and MinGW64

Bear builds under MSYS2's Unix-like environments (MINGW64, UCRT64,
CLANG64, CLANGARM64) with the Rust toolchain and a C compiler, as
[`INSTALL.md`](https://github.com/rizsotto/Bear/blob/master/INSTALL.md)
lists. `$MINGW_PREFIX` points at the environment you launched
(`/mingw64`, `/ucrt64`, `/clang64`, and so on) and is the natural
install prefix:

```sh
cargo build --release
PREFIX="$MINGW_PREFIX" ./scripts/install.sh
```

When packaging, stage the files with `DESTDIR` and keep `PREFIX` the
on-system path:

```sh
DESTDIR="$pkgdir" PREFIX="$MINGW_PREFIX" ./scripts/install.sh
```

Only `bear-driver` and `bear-wrapper` are installed; there is no
preload library to package.

Related: [Configure Bear](../reference/configuration.md) for every key,
[Troubleshooting](../guides/troubleshooting.md) for output that comes
out wrong, and the [Recipes](../guides/recipes/index.md) index for
other tasks.
