<!-- Diataxis type: how-to -->

# Use Bear with a vendor embedded toolchain

Run the project's Makefile under Bear exactly as you already build it:

```sh
bear -- make
```

This covers QNX Momentics, Microchip's MPLAB X (XC8), and Texas
Instruments' compilers. All build through a Makefile (MPLAB X and Code
Composer Studio generate one), so Bear needs no special setup. See
[Supported compilers](../../reference/supported-compilers.md) for the
names and `as:` values of every family.

## QNX

Bear recognizes `qcc` and `q++`, QNX Neutrino's compiler drivers, under
the `qnx` family, parsed with GCC's flag rules (QNX 8 ships a GCC
12.2-based toolchain). Unlike GCC or Clang, they are not recognized with a
cross-compilation prefix or a version suffix.

A QNX SDP also has `ntoARCH`-prefixed GCC binaries (`ntoaarch64-gcc`,
`ntox86_64-gcc`, and so on). Because their names end in `-gcc`, they are
recognized as `gcc`, not `qnx`, and parsed with GCC's flag rules.

## Microchip XC8 / MPLAB X

Bear recognizes `xc8-cc` (XC8 v2.30 and later) and the older `xc8` as the
`gcc` family. XC16 and XC32 use `xc16-gcc` and `xc32-gcc`, which match
GCC's cross-compilation prefix pattern.

MPLAB X generates a Makefile for every build configuration, and its
"Build" button uses it. Run `bear -- make` from the project directory that
holds it.

## Texas Instruments

Bear recognizes `tiarmclang`, TI's Clang-based compiler for Arm targets,
under the `clang` family (not a TI-specific id, and not `armclang`, which
names Arm Ltd.'s own Compiler 6 instead).

TI's earlier, non-Clang Code Generation Tools are recognized under the
`ti_cgt` family: one driver per target, `armcl`, `cl6x`, `cl7x`,
`cl2000`, `cl430`, and `clpru`, all sharing one option dialect that is
not GCC's. Bear parses them with TI's flag rules, so it reads
`--include_path=` as an include path and takes `output` from
`--output_file`.

Code Composer Studio generates a makefile per build configuration under
the configuration's own directory (`Debug`, `Release`), and drives the
build through it. Run `bear -- make` from that directory.

One TI invocation deliberately yields no entry: the link step. CCS links
through the same driver with `-z`, which hands the rest of the command
line to the linker, so the object list and the linker command file that
follow are not read as translation units.

## Related pages

- [Generate compile_commands.json when cross-compiling](cross-compilation.md)
  for cross-compilation prefixes and version suffixes.
- [Generate compile_commands.json for an STM32 or arm-none-eabi
  project](embedded-arm.md) for bare-metal Arm GCC and Arm Compiler 6.
- [Recipes](index.md) for the other tasks.
