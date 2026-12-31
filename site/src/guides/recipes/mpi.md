<!-- Diataxis type: how-to -->

# Generate compile_commands.json for an MPI project

Run the build under Bear exactly as you would without MPI:

```sh
bear -- make
```

Bear recognizes `mpicc`, `mpicxx`, `mpifort` and the Intel MPI wrappers,
and records the wrapper call itself, with no configuration. See [MPI
compiler wrappers](../../reference/supported-compilers.md#mpi-compiler-wrappers).

## Open MPI/MPICH vs. Intel

Open MPI's and MPICH's wrappers are the `mpi` family and use the GCC flag
table. Intel's wrappers (`mpiicc`, `mpiifort` and the rest) belong to
`intel_cc` and `intel_fortran` instead, so Intel's own flags parse
correctly. See [Use Bear with Intel oneAPI compilers](intel-oneapi.md).

## What actually lands in the entry

Given

```sh
mpicc -c main.c -o main.o
```

where `mpicc` is a script that execs `gcc` with `-I/opt/mpi/include
-L/opt/mpi/lib` prepended, the entry Bear writes is

```json
[
  {
    "file": "main.c",
    "arguments": ["mpicc", "-c", "main.c", "-o", "main.o"],
    "directory": "/path/to/project",
    "output": "main.o"
  }
]
```

`arguments` holds the command as the build wrote it: no `gcc`, and none
of the wrapper's own `-I`/`-L` flags. A tool that needs those flags to find
MPI headers should ask the wrapper; clangd does this with
`--query-driver=/path/to/mpicc`.

## The compiler the wrapper execs is usually not a second entry

In preload mode Bear also sees the compiler that the wrapper runs. The
default duplicate filter (`directory` and `file`) keeps only the first of
the two, the wrapper's call. The inner call gets its own entry only if you
add `arguments` to `filter.duplicates` (see [Configure
Bear](../../reference/configuration.md#filter)).

MPICH's compiler-override options `-cc=`, `-cxx=` and `-fc=` also work
without the `=` (`-cc gcc`).

## Related pages

- [Use Bear with ccache, distcc, or icecc](ccache-distcc-icecc.md) for
  launchers, where Bear records the wrapped compiler instead.
- [Recipes](index.md) for the other tasks.
