<!-- Diataxis type: how-to -->

# Generate compile_commands.json when cross-compiling

Run the cross build under Bear exactly as you would run it directly:

```sh
bear -- make
```

Bear records the compiler path the build ran and its arguments as they
were, including a target prefix such as `arm-none-eabi-gcc` and flags such
as `--sysroot=/opt/arm-sdk/sysroot`. By default it also expands `@file`
response files and folds a few environment variables into the arguments
(`entry.arguments` in [Configure
Bear](../../reference/configuration.md)).

## Prefixed and version-suffixed names

GCC, Clang, NVIDIA's `nvcc`, Flang, and Vala's `valac` are recognized
with a target prefix, a version suffix, or both. Not every family is: see
[Cross-compiler prefixes and version
suffixes](../../reference/supported-compilers.md#cross-compiler-prefixes-and-version-suffixes).

## When preload cannot reach the compiler

Preload is the default interception method on Linux and the BSDs. Its
library is built for the host's ELF class. Many vendor cross-toolchains,
older embedded SDKs above all, ship a 32-bit compiler driver even for a
64-bit host. Loading the 64-bit library into it fails with a "wrong ELF
class" error from the dynamic linker. The build still completes, but the
source file is silently missing from `compile_commands.json`.

A glibc symbol-version mismatch fails in a similar way: see
[Troubleshooting](../troubleshooting.md#glibc-version-errors-in-cross-compilation).

In both cases switch to wrapper mode. It replaces the compiler executable
instead of injecting into it, so the ELF class and glibc do not matter:

```yaml
schema: 5
intercept:
  mode: wrapper
```

A "configure" step that detects compilers on its own then has to run
under Bear too. See [How Bear
works](../../understanding/how-it-works.md#two-ways-to-capture-a-real-build)
for what each method can reach.

## Related pages

- [Generate compile_commands.json for an STM32 or arm-none-eabi
  project](embedded-arm.md) for the Arm bare-metal case.
- [Use Bear with a vendor embedded toolchain](vendor-embedded.md) for
  QNX, Microchip XC8, and Texas Instruments.
- [Generate compile_commands.json for a Makefile project](compile-commands-for-makefile.md)
  for the general Make workflow.
- [Recipes](index.md) for the other tasks.
