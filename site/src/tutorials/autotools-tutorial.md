<!-- Diataxis type: tutorial -->

# Build an autotools project under Bear

By the end of this page you will have built libtasn1 4.20.0 the
ordinary way and under Bear, and compared what each run leaves behind.
[Install Bear](../installation.md) first. [Getting started with
Bear](getting-started.md) is a shorter first run on a plain Makefile
project.

## Get a real project

libtasn1 is a small GNU library built with automake and autoconf, a
common shape for the C and C++ projects Bear targets. Its release
tarball ships a generated `configure` script, so building it needs
nothing beyond a C compiler and `make`, no autoconf or automake
installed. Download and extract it:

```sh
curl -fsSL -O https://ftp.gnu.org/gnu/libtasn1/libtasn1-4.20.0.tar.gz
tar xzf libtasn1-4.20.0.tar.gz
cd libtasn1-4.20.0
```

GNU's release tarballs do not change after release, so this download
always matches this checksum:

```shell
$ sha256sum libtasn1-4.20.0.tar.gz
92e0e3bd4c02d4aeee76036b2ddd83f0c732ba4cda5cb71d583272b23587a76c  libtasn1-4.20.0.tar.gz
```

## Build it the ordinary way

```sh
./configure
make
```

This builds `libtasn1.so` under `lib/.libs/`, the same as it would for
anyone packaging or installing this library. Look for a compilation
database and there is none:

```shell
$ ls compile_commands.json
ls: cannot access 'compile_commands.json': No such file or directory
```

`configure` and `make` have no notion of a compilation database.

## Build it under Bear

Start from a clean tree and repeat the same two commands, this time
running `make` under Bear:

```sh
make distclean
./configure
bear -- make
```

Only `make` runs under Bear. Preload interception, the default on Linux,
watches every process that `make` starts, so `configure` does not need to
run under Bear.

## Look at the result

```shell
$ grep -c '"file":' compile_commands.json
34
```

libtasn1's `Makefile.am` recurses into six subdirectories, and each one
contributes its own entries: `lib` (9), `lib/gl` (3), `src` (4),
`src/gl` (14), `examples` (3), `fuzz` (1). If you get fewer, check
whether `make` stopped early: this release also builds its Texinfo
manual, which needs `makeinfo` from the `texinfo` package, and a failure
there ends the recursion before the last directories are reached. Bear
records what the build got to, so a build that stops early gives a
database that stops with it.

Here is one entry from `lib`:

```json
{
  "file": "ASN1.c",
  "arguments": [
    "/usr/bin/gcc",
    "-DHAVE_CONFIG_H",
    "-I.",
    "-I..",
    "-I./gl",
    "-I./includes",
    "-DASN1_BUILDING",
    "-fanalyzer",
    "-Wall",
    "-Wextra",
    "-Wshadow",
    "-Wwrite-strings",
    "...",
    "-g",
    "-O2",
    "-c",
    "ASN1.c",
    "-fPIC",
    "-o",
    ".libs/ASN1.o"
  ],
  "directory": "/home/you/libtasn1-4.20.0/lib",
  "output": ".libs/ASN1.o"
}
```

(the real entry lists several dozen more `-W` flags; they are elided
above with `...`)

And one from `src/gl`:

```json
{
  "file": "cloexec.c",
  "arguments": [
    "/usr/bin/gcc",
    "-DHAVE_CONFIG_H",
    "-I.",
    "-I../..",
    "-Wno-cast-qual",
    "-Wno-conversion",
    "-Wno-sign-compare",
    "-Wno-unused-function",
    "-Wno-unused-parameter",
    "-g",
    "-O2",
    "-c",
    "cloexec.c",
    "-fPIC",
    "-o",
    ".libs/libsgl_la-cloexec.o"
  ],
  "directory": "/home/you/libtasn1-4.20.0/src/gl",
  "output": ".libs/libsgl_la-cloexec.o"
}
```

`lib` turns on a wall of analyzer and style warnings for libtasn1's own
code; `src/gl` turns most of them back off, because that directory holds
gnulib's imported replacement sources. Each entry has the flags that
compiled its file.

## Use the database: clangd

```shell
$ clangd --check=lib/ASN1.c
I[...] Compile command from CDB is: [/home/you/libtasn1-4.20.0/lib] /usr/bin/gcc -DHAVE_CONFIG_H -I. -I.. -I./gl -I./includes -DASN1_BUILDING -fanalyzer -Wall -Wextra ... -g -O2 -c -fPIC -o .libs/ASN1.o -resource-dir=... -- /home/you/libtasn1-4.20.0/lib/ASN1.c
```

clangd pulled the same flags straight out of `compile_commands.json`,
directory and all. See [Set up clangd for a project without
CMake](../guides/recipes/clangd-setup.md) for the editor side of this hand-off.

## Build it again, in wrapper mode

Wrapper mode puts wrapper executables on `PATH` in place of the real
compilers. A step that looks up the compiler and records it has to see the
wrapper, or the build later runs the real compiler and Bear sees nothing.
For libtasn1 that step is `./configure`. See [How Bear
works](../understanding/how-it-works.md) for both methods.

Write a `bear.yml` next to the source tree:

```yaml
schema: 5
intercept:
  mode: wrapper
```

Bear finds `bear.yml` in the current directory or any parent on its own,
so no flag is needed; naming it explicitly with `--config bear.yml` works the
same way. This same file selects wrapper mode as the interception method
on every platform, including Linux and the BSDs, where preload is
otherwise the default. [Configure Bear](../reference/configuration.md) covers the
rest of the file's keys and the other places Bear looks for it.

From a clean tree, run `configure` and `make` as two separate Bear
invocations, in order:

```sh
make distclean
bear --config bear.yml -- ./configure
bear --config bear.yml --overwrite -- make
```

The first command writes a database of its own: six entries, all of them
`configure`'s own throwaway compiler probes (`conftest.c` and similar,
plus a libtool probe under a temporary directory), not libtasn1's
sources. The second command writes the same 34 entries as the preload
build above. `--overwrite` discards the probe entries.

## Next steps

- [Generate compile_commands.json for a Makefile
  project](../guides/recipes/compile-commands-for-makefile.md) for
  everyday Make and autotools builds.
- [Recover compile_commands.json from a build
  log](compile-commands-from-a-build-log.md) if you cannot run the build
  yourself, only read its log.
- [How Bear works](../understanding/how-it-works.md) for the interception
  mechanism.
