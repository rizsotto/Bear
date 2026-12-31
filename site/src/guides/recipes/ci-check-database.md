<!-- Diataxis type: how-to -->

# Fail a CI job when compile_commands.json is stale

Run `bear check` in the job. It exits `0` when a rewrite would leave
the database alone, `3` when it would change at least one entry and `1`
when the database is empty, so a CI step fails on a stale or empty
database with no extra scripting:

```sh
bear check -i compile_commands.json
```

`bear check` reads the database and the project's configuration file.
It writes nothing and prints nothing on standard output. See
[`bear check`](../../reference/command-line.md#bear-check) for the
options and [Exit status](../../reference/exit-status.md) for the exit
codes.

## Read the findings

Each finding is one warning on standard error, naming the entry's file
and the configuration key that decides it. The last line is the command
that fixes them:

```
bear: warning: src/old.c: dropped by filter.missing_sources (source gone)
bear: warning: src/a.c: launcher 'ccache' would be dropped
bear: 2 problems in 2 entries; fix with: bear rewrite -i compile_commands.json
```

Run the printed command, review the change, and commit the result. A
database that a `bear rewrite` already wrote passes.

Entries of a compiler Bear does not recognize are findings that share
one warning. A rewrite would delete them, so when there is no other
finding the last line names the fix that keeps them:

```
bear: warning: 2 entries of unrecognized compilers would be dropped; name one in recognize to keep it
bear: 2 problems in 2 entries; fix with: a recognize item for the compiler
```

Add the compiler to [`recognize`](../../reference/configuration.md#recognize)
in `bear.yml`. To drop its entries instead, run `bear rewrite` once.

## Run it in GitHub Actions

`compile_commands.json` must be committed, because `bear check` reads
it from the checkout. Install Bear on the runner first, then:

```yaml
- run: bear check
```

Any non-zero exit fails the step. Exit `3` means findings. `1` is an
empty database, or an error such as an input that cannot be read. `2` is
a malformed command line, such as an events file given as the input.

## Check a database the job has just built

`bear -- make` exits with the status of `make`, also when the database is
empty. Run the check after it to fail on an empty one:

```sh
bear -- make
bear check
```

This does not prove that the database is complete. Bear writes no entry
for a file the build did not compile, or for a compiler it does not
recognize, so there is nothing for the check to find. When every source
must be there, compare the database with the project's own list of files.
The rewrite makes a copy with full paths, so the two can be compared:

```sh
bear -- make
bear rewrite --overwrite -i compile_commands.json -o resolved.json \
    --set entry.directory.path=canonical --set entry.file.path=canonical
git ls-files 'src/*.c' | while read -r file; do
    grep -qF "\"file\": \"$(pwd -P)/$file\"" resolved.json || { echo "missing: $file"; exit 1; }
done
```

A cached build directory is the usual reason for a missing file: an
up-to-date object is not compiled again. Build from clean.

## Check a database from another machine

Check a database that was recorded elsewhere, such as a container or a
build agent, with `--no-local-lookups`. The checks that need this
machine's files, such as the missing-source check, then give no
findings:

```sh
bear check --no-local-lookups -i compile_commands.json
```

## Validate the configuration file

A configuration file with an unknown key or a bad value is an error.
`bear config show` reads the file as a run would, so a CI step can
validate it without a build:

```sh
bear config show > /dev/null
```

It exits `0` once the configuration is printed, and non-zero with
nothing on standard output when the file cannot be used. Pass `-c` for a
file that is not found automatically. See [Configuration](../../reference/configuration.md).

Related: [Find out why a file is missing from
compile_commands.json](explain-a-missing-file.md) for a single entry,
and the [Recipes](index.md) index for other tasks.
