<!-- Diataxis type: how-to -->

# Rewrite, clean up or merge an existing compile_commands.json

Run `bear rewrite` on a database that is already there. It reads the file
as a list of compiler calls, applies Bear's filters and settings, and
writes the database back, without running the build:

```sh
bear rewrite -i build/compile_commands.json -o compile_commands.json
```

This works for a database that CMake, Ninja or Meson wrote, for one that
Bear wrote earlier, and for several of them at once. Bear tells a
database from an event file by its content, so the file name does not
matter. A relative `directory` is taken against the folder of the input
file.

## Rerun the build after a few edits

`bear -- make` merges into the `compile_commands.json` that is already
there. Rebuilt files get their new entries, and nothing else is lost, so
run it again after each edit, no `make clean` needed. How the merge
decides is in [How Bear merges entries into
compile_commands.json](../../understanding/how-merging-works.md).

## Clean up a database CMake exported

Rewrite in place to drop launchers such as `ccache`, and to apply
filters:

```sh
bear rewrite -i compile_commands.json
```

The output defaults to `compile_commands.json`, so the file is read and
written back. An in-place rewrite does not merge: what the rewrite drops
is gone, and the file holds exactly the rewritten input. Keep a copy if
you want one.

Filters and other settings come from a `bear.yml` that Bear finds from
the current directory upwards, or from `--config`. A `bear.yml` in this or a parent directory changes the result, so pass `--config` to be sure which file applies. To exclude a source
tree (the generated code of `gen`, for example):

```yaml
schema: 5
filter:
  sources:
    exclude: [gen]
```

An entry whose compiler Bear does not recognize is dropped, and Bear
prints one warning with the count. Name the compiler in a `recognize` hint
to keep those entries: see [Configure Bear](../../reference/configuration.md).
To add header entries for clangd to a database that CMake wrote, set
`headers.from` once on the command line:

```sh
bear --set headers.from=siblings rewrite -i build/compile_commands.json -o compile_commands.json
```

See [clangd has no compile command for a header](headers.md) for the
choices.

To see what a rewrite would change before it does, run `bear check` on
the file (see [Fail a CI job when compile_commands.json is
stale](ci-check-database.md)).

## Merge the databases of several build directories

Give `-i` once per database:

```sh
bear rewrite -i core/build/compile_commands.json \
             -i plugins/build/compile_commands.json \
             -o compile_commands.json
```

Entries from different build directories all stay, because the default
duplicate match includes the `directory`. When two inputs hold the same
file in the same directory, the earlier `-i` wins. Put the database you
want to win first. Standard input counts as one input, `-` once at most.
If one input cannot be read, Bear writes nothing and the old output stays.

An event file and a database can be mixed in one run, for example a
fresh capture with a CMake export:

```sh
bear rewrite -i captured.json -i build/compile_commands.json -o compile_commands.json
```

The output is merged into the existing `compile_commands.json` in the
same way. Add `--overwrite` to replace the file with the merged inputs
alone.

## Move a database between machines

Capture where the build runs, then rewrite on the machine that has the
editor. Pass `--no-local-lookups`, because the sources are not there,
and map the paths with `entry.paths.remap`:

```sh
bear rewrite --no-local-lookups -i raw.json -o compile_commands.json
```

The full flow, with the remap rule, is in [Run Bear inside a Docker
container](docker.md#remap-the-container-path-to-the-host-path).

## Remove stale entries

A merge drops an entry when its source file is gone. Delete a file and
the next `bear -- make` or `bear rewrite` run removes its entry.

Everything else stays until you replace the database. A file dropped
from the Makefile, or a second build directory, keeps its entries. Rebuild
from clean with `--overwrite`:

```sh
make clean
bear --overwrite -- make
```

`bear rewrite --overwrite -i old.json -o compile_commands.json` does the
same for an existing database: it writes the input alone and ignores the
file that was there.

Back to the [recipe index](index.md).
