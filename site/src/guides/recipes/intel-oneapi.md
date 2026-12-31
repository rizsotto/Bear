<!-- Diataxis type: how-to -->

# Use Bear with Intel oneAPI compilers

Source the oneAPI environment script for the current shell, then run the
build under Bear exactly as you would for any other compiler:

```sh
source /opt/intel/oneapi/setvars.sh
bear -- make
```

`setvars.sh` puts `icx`, `icpx`, `ifx` and the other oneAPI drivers on
`PATH`. Without it, `bear -- make` runs the same programs as plain `make`,
and the database names the system compiler.

## Which family each driver is recognized as

`icx`/`icpx` (current oneAPI) and `icc`/`icpc` (Classic) are the
`intel_cc` family. The Fortran drivers `ifort` and `ifx` are
`intel_fortran`. See [Supported
compilers](../../reference/supported-compilers.md), or run
`bear explain --compilers` for your installed version.

Intel's MPI wrappers (`mpiicc`, `mpiifx` and the rest) are in these two
families too: see [Generate compile_commands.json for an MPI
project](mpi.md).

## If a driver is not recognized

A build that calls the compiler through a renamed copy or a nonstandard
path (a custom install, a CI image that symlinks `icx` to something else)
needs a `recognize:` hint:

```yaml
schema: 5
recognize:
  - match: /opt/custom/bin/icx-wrapper
    as: intel_cc
```

Use `as: intel_fortran` for a renamed Fortran driver. See [`recognize`
hints](../../reference/supported-compilers.md#recognize-hints)
and [Configure Bear](../../reference/configuration.md).

Back to the [recipe index](index.md).
