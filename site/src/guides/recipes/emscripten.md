<!-- Diataxis type: how-to -->

# Generate compile_commands.json for an Emscripten project

Run the build under Bear, with Bear as the outermost command:

```sh
bear -- emmake make
```

`emmake` sets `CC`/`CXX` to `emcc`/`em++` and runs `make`. Bear sees
those calls only if it is the outermost command, so use this order.

`emcc`, `em++` and their `.py` spellings are recognized as the `clang`
family. There is no `emscripten` value for `as`: use `clang` if an `emcc`
at a nonstandard path needs a `recognize:` hint. See [Supported
compilers](../../reference/supported-compilers.md).

## CMake projects: emcmake

`emcmake` only generates a build tree set up for `emcc`/`em++`. Run the
build step under Bear:

```sh
emcmake cmake -B build
bear -- cmake --build build
```

In wrapper mode (the default on macOS and Windows, or set with
`intercept.mode: wrapper`), run the generation step under Bear as well,
and discard its entries with `--overwrite` on the build:

```sh
bear -- emcmake cmake -B build
bear --overwrite -- cmake --build build
```

## clangd and an `emcc` entry

clangd does not know `emcc` as it knows `clang`. If it cannot find the
built-in include paths and default target, point it at the real driver
with `--query-driver`:

```sh
clangd --query-driver=/path/to/emcc
```

## Related pages

- [Set up clangd for a project without CMake](clangd-setup.md).
- [Recipes](index.md) for the other tasks.
