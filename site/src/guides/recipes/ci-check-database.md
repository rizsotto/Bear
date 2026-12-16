<!-- Diataxis type: how-to -->

# Fail a CI job when compile_commands.json is stale

Run `bear check` in the job. It exits `0` when a rewrite would leave
the database alone and `3` when it would change at least one entry, so
a CI step fails on a stale database with no extra scripting:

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

Entries of a compiler Bear does not recognize are not findings. One
warning counts them, and the exit code stays `0`.

## Run it in GitHub Actions

`compile_commands.json` must be committed, because `bear check` reads
it from the checkout. Install Bear on the runner first, then:

```yaml
- run: bear check
```

Any non-zero exit fails the step. Exit `3` means findings. `1` is an
error such as an input that cannot be read, and `2` is a malformed
command line, such as an events file given as the input.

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
