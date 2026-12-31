<!-- Diataxis type: how-to -->

# Use Bear with Cray and NVIDIA HPC compilers

Load the programming environment module for the current shell, then run
the build under Bear:

```sh
module load PrgEnv-cray
bear -- make
```

On an HPE Cray system the loaded module selects the toolchain:
`module load` rewrites `PATH` for the shell that runs it. Bear needs
nothing else. The same applies to an NVIDIA HPC SDK module
(`module load nvhpc`).

## Recognized drivers

Bear recognizes these directly:

- Cray C and C++: `craycc`, `crayCC`, `craycxx` (family `cray_cc`);
- Cray Fortran: `crayftn`, `ftn` (`cray_fortran`);
- NVIDIA HPC SDK: `nvc`, `nvc++`, `nvfortran`, and the old PGI names
  `pgcc`, `pgc++`, `pgfortran` (`nvidia_hpc`).

See [Supported compilers](../../reference/supported-compilers.md) for the
full table.

## `cc`, `CC`, and `ftn`: the PrgEnv wrapper names

On a Cray system `cc` and `CC` can be CCE, GCC or another compiler,
depending on the loaded module. So Bear runs `--version` once to classify
them (see [Ambiguous
names](../../reference/supported-compilers.md#ambiguous-names)). The probe
answers `gcc` or `clang` only, never `cray_cc`. Add a `recognize:` item
when you need the exact family, or when the probe fails.

`ftn` is always recognized as Cray Fortran (`cray_fortran`). If a module
on your system makes `ftn` front another Fortran compiler, override it:

```yaml
schema: 5
recognize:
  - match: /opt/cray/pe/craype/default/bin/ftn
    as: intel_fortran
```

## Related pages

- [Generate compile_commands.json for an MPI project](mpi.md) if the
  build also calls `mpicc`/`mpifort` directly.
- [Configure Bear](../../reference/configuration.md) for the `recognize:` section.
- [Recipes](index.md) for the other tasks.
