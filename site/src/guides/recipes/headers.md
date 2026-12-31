<!-- Diataxis type: how-to -->

# clangd has no compile command for a header

clangd already guesses a compile command for a header with no entry of
its own, by borrowing the flags of a compiled source file nearby, and for
many projects that guess is good enough as it stands. When it is not -
the borrowed flags are wrong for this header, or there is no source
nearby to borrow from - turn on header-entry synthesis in Bear's
configuration file:

```yaml
schema: 5
headers:
  from: siblings
```

This makes Bear write a real entry for the header itself, cloned from a
compiled source's arguments with the source path swapped in for the
header's and the output flag removed, instead of leaving clangd to infer
one. The full set of `headers:` keys and their defaults is on [Configure
Bear](../../reference/configuration.md#headers).

## Telling the situations apart

Run clangd against the header directly and read the log line it prints
while loading the database:

```sh
clangd --check=path/to/header.h
```

- `Compile command from CDB is: ...` - the database already has a real
  entry for this header. Nothing to fix.
- `Compile command inferred from some_source.c is: ...` - clangd found no
  entry but borrowed one from a nearby source. This is often fine as it
  stands; look at whether the borrowed flags actually apply to the header
  (same defines, same target) before changing anything.
- `Generic fallback command is: ...` - clangd found no entry and no
  neighbor to borrow from at all. This is the case synthesis exists for.

## When to turn it on

clangd's guess often works, even across directories: for `include/greet.h`
it can borrow from `src/greet.c`. Turn synthesis on only when one of these
is true:

- the flags a neighboring source would donate are wrong for this header
  (a different target, different defines, a header shared across parts
  of the build that compile differently);
- no compiled source is in reach to donate flags from at all (the
  `Generic fallback command` case above);
- a consumer needs a real database entry rather than clangd's own
  inference - running `clang-tidy` directly against the header, or
  another tool that reads `compile_commands.json` without clangd's
  fallback logic.

## Choosing a strategy

Two strategies are available, and they reach different headers:

- **`siblings`** clones flags from a compiled source in the same
  directory as the header. It needs nothing from the build, but it
  reaches only headers that share a directory with a compiled source: in
  a split `include/` + `src/` layout it picks up a header beside `.c`
  files in `src/`, but not one alone in `include/`. Its flags are
  approximate: the source next to the header may not be the one that
  includes it.
- **`dependency-files`** reads the make-style `.d` files the build
  already left on disk (from `-MMD`, `-MD`, or an equivalent flag) and
  synthesizes an entry for every header named as a prerequisite,
  wherever it lives. Before choosing it, look for `*.d` files next to the
  object files, or for `-MMD`/`-MD` in the compiler flags. Without them
  synthesis silently reaches no headers.

Start with `siblings` when the headers sit next to the sources that use
them. Use `dependency-files` when they do not, or when the borrowed flags
are wrong, and the build writes `.d` files.

See also [Bear produces an empty
compile_commands.json](empty-compilation-database.md) for a database
missing more than header entries, and the [Recipes](index.md) index.
