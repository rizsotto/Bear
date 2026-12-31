<!-- Diataxis type: how-to -->

# Generate compile_commands.json for a CMake project

CMake writes `compile_commands.json` itself; turn that on before reaching
for Bear:

```sh
cmake -B build -DCMAKE_EXPORT_COMPILE_COMMANDS=ON
cmake --build build
```

CMake places the file in the build directory, the one passed to `-B`
(`build` above), not the source tree. Setting the same variable through a
`CMakePresets.json` `cacheVariables` entry, instead of the `-D` flag on
the command line, has the same effect. Point your editor at the file
this produces: see [Set up clangd for a project without
CMake](clangd-setup.md).

For an ordinary CMake project this export is better than Bear.

## Generators that ignore the variable

CMake implements `CMAKE_EXPORT_COMPILE_COMMANDS` only for the Makefile
and Ninja generators. With the Visual Studio and Xcode generators no
`compile_commands.json` appears. Use Bear on whatever runs the compiler:

```sh
bear -- cmake --build build
```

## When the export does not match what actually ran

CMake writes the export when it configures the project, so it holds the
commands CMake intends to run. These make the real build differ:

- a compiler launcher in front of the compiler
  (`CMAKE_C_COMPILER_LAUNCHER`, `CMAKE_CXX_COMPILER_LAUNCHER`, or a
  `ccache`/`distcc` setup in the toolchain file; see [Use Bear with
  ccache, distcc, or icecc](ccache-distcc-icecc.md));
- a wrapper script standing in for the compiler;
- a custom command or custom target that compiles something outside
  CMake's own compile rules.

Bear records what the build ran instead:

```sh
bear -- cmake --build build
```

## A superbuild, or CMake as one step of a larger build

In a superbuild, or a Makefile that runs `cmake` among other steps,
CMake's export covers only the CMake part. Run the whole build under Bear
to get every compiler call into one database:

```sh
bear -- make
```

or, when the top-level driver is itself CMake:

```sh
bear -- cmake --build .
```

## If the project does not use CMake

Other build systems can write `compile_commands.json` too. Use that when
it matches what the build runs:

- Ninja: `ninja -t compdb > compile_commands.json`
- Qbs: `qbs generate --generator clangdb`
- Waf: load the `clang_compilation_database` tool from `wscript`, then
  run `waf clangdb`
- Bazel: no native flag, but [Hedron's Compile Commands
  Extractor](https://github.com/hedronvision/bazel-compile-commands-extractor)
  does the same job as a third-party target
- Clang itself: pass `-MJ <fragment>.json` to every invocation and
  concatenate the fragments into a single JSON array

To clean up or merge such an export without a build, see [Rewrite, clean
up or merge an existing
compile_commands.json](rewrite-a-compilation-database.md).

## clangd cannot find the file CMake wrote

The file is in the build directory, not the project root. See [Set up
clangd for a project without CMake](clangd-setup.md) to point clangd at
it, and [Bear produces an empty
compile_commands.json](empty-compilation-database.md) if the file is
there but entries are missing.

Related: [Generate compile_commands.json for a Makefile
project](compile-commands-for-makefile.md) and the [Recipes](index.md)
index.
