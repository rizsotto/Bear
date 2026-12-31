<!-- Diataxis type: how-to -->

# Generate compile_commands.json for an STM32 or arm-none-eabi project

Run the project's Makefile under Bear:

```sh
bear -- make
```

Bear recognizes both bare-metal Arm toolchains: GNU Arm Embedded GCC
(`arm-none-eabi-gcc`, `arm-none-eabi-g++`) and Arm Compiler 6
(`armclang`, `armclang++`, the compiler behind Keil MDK). See [Supported
compilers](../../reference/supported-compilers.md) for all the names.

## Where STM32CubeIDE's Makefile actually is

STM32CubeIDE generates one Makefile per build configuration, in a
directory named for it (`Debug`, `Release`, or a custom name). The IDE's
"Build" button runs that file. Build the configuration once in the IDE,
then run Bear there:

```sh
cd Debug
bear -- make
```

If the IDE already built the configuration, `make` has nothing to do and
Bear records nothing. Force a rebuild, for example with
`bear -- make clean all`. A CubeMX-generated project (no IDE) has its
Makefile at the project root.

## When preload cannot inject into the compiler

Some STM32CubeIDE and Keil MDK installations ship a 32-bit compiler
driver even on a 64-bit host. Preload, the default on Linux, cannot inject
into it: the build completes, but the source file is silently missing from
`compile_commands.json`. The fix is `intercept.mode: wrapper`: see
[Generate compile_commands.json when
cross-compiling](cross-compilation.md#when-preload-cannot-reach-the-compiler).

## What clangd needs for a bare-metal entry

An entry names the cross compiler and keeps the project's flags. Without
[`--query-driver`](https://clangd.llvm.org/config#compileflags) pointed at
that compiler, clangd parses the entry with its own host Clang, which
rejects flags such as `-mcpu=cortex-m4`, `-mthumb` and
`--specs=nano.specs` with "unknown argument".

`--query-driver=/path/to/arm-none-eabi-gcc` makes clangd ask the real
compiler for its target and built-in include paths. Without that option,
strip the GCC-specific flags in `.clangd`:

```yaml
CompileFlags:
  Remove: [-mcpu=*, -mthumb, --specs=*]
```

## Related pages

- [Use Bear with a vendor embedded toolchain](vendor-embedded.md) for
  QNX, Microchip XC8, and Texas Instruments' Arm toolchain.
- [Set up clangd for a project without CMake](clangd-setup.md).
- [Recipes](index.md) for the other tasks.
