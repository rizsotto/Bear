<!-- Diataxis type: how-to -->

# Generate compile_commands.json for a CUDA project

Run the build under Bear exactly as you already run it:

```sh
bear -- make
```

Bear recognizes `nvcc` as the `cuda` family (`as: cuda`), also with a
target prefix or a version suffix (`aarch64-linux-gnu-nvcc`,
`nvcc-12.0`). `nvcc` flags such as `--gpu-architecture`, `-gencode` and
`-Xcompiler` stay in `arguments` as written:

```json
[
  {
    "file": "main.cu",
    "arguments": ["nvcc", "-c", "main.cu", "-o", "main.o"],
    "directory": "/path/to/project",
    "output": "main.o"
  }
]
```

## clangd and clang-tidy do not speak the same nvcc dialect

`nvcc` has its own flags, not those of Clang's CUDA mode. `-gencode`,
`--generate-code`, `-Xcompiler`, `-Xptxas` and `--extended-lambda` can
make clangd or clang-tidy reject an entry's command line. Bear has no
option to remove single flags from an entry, so fix it on the consumer
side. A `.clangd` file can strip them:

```yaml
CompileFlags:
  Remove: [-gencode*, --generate-code*, -Xcompiler*, -Xptxas*, --extended-lambda]
```

To silence clangd on `.cu` files instead:

```yaml
If:
  PathMatch: .*\.cu
Diagnostics:
  Suppress: '*'
```

Or drop CUDA sources from the database entirely with a `filter.sources` rule in
`bear.yml` (see [Configure
Bear](../../reference/configuration.md#filter)):

```yaml
filter:
  sources:
    exclude: ["*.cu"]
```

## nvcc's host-compiler sub-invocations

`nvcc` compiles the host side of a `.cu` file by running the host
compiler (`gcc`, `clang` or `cl`) on a generated intermediate file. Bear
records that call too. Its file name differs from the `.cu` file, so the
database gets two entries. The second is rarely useful, because the file
is gone after the build. Exclude it with a `filter.sources` rule, by the
name your `nvcc` generates (for example `"*.cudafe1.cpp"`) or by its
temporary directory.

## Related pages

- [Supported compilers](../../reference/supported-compilers.md).
- [Set up clangd for a project without CMake](clangd-setup.md).
- [Recipes](index.md) for the other tasks.
