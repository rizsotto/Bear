<!-- Diataxis type: reference -->

# Exit status

Modes that run a build report the build's own outcome; modes that only
transform data report whether Bear understood its input.

| Mode | Exit status |
|---|---|
| `bear -- <build>` (combined) | The build's exit code, byte for byte: `0` on success, the same non-zero code otherwise. When a signal kills the build, Bear ends by the same signal. |
| `bear intercept -- <build>` | Same as combined: the build's exit code. |
| `bear rewrite` | `0` when at least one input event was understood, or the input was empty. Non-zero when the input was non-empty and every event was rejected. For a compilation database: `0` when at least one entry was valid, even if none is written, or when it is an empty array. Non-zero when it holds entries but no valid one, or breaks before its first entry. |
| `bear check` | `0` when a rewrite would leave the inputs alone. `3` when it would change or drop at least one entry, those of an unrecognized compiler included. `1` when the inputs hold no entry, or for an error of Bear's own, such as an input that cannot be read, and `2` for a malformed invocation, such as an events file as input. |
| `bear explain` | `0` when the input could be read, whatever happened to each execution. Non-zero when it cannot be read. |
| `bear parse sh` | `0` when at least one line parsed as a shell command, even when none of them named a recognized compiler, or when the input was empty. Non-zero when the input was non-empty and every line was skipped. |
| `bear explain --compilers` | Always `0`. |
| `bear config init` | `0` once the starter file is printed. |
| `bear config show` | `0` once the configuration is printed. Non-zero, with nothing on standard output, when the configuration cannot be used. |
| `bear --help` (or a subcommand's `--help`) | Always `0`. |
| A malformed invocation (unknown flag, missing build command) | Non-zero (`2`), reported before anything runs. |
| A run mode removed in 5.0 (`bear semantic`, `bear parse-sh`) | `2`, reported before anything runs. The error names the command that replaces it. |

See [command-line options](command-line.md) for what each mode does.

## Notes

**A build killed by a signal ends Bear by the same signal (Unix).** A shell
shows the same signal name and status as for the build alone: `130` for
`SIGINT`, `143` for `SIGTERM`. Bear turns its own core dump off, so the
shell does not print "(core dumped)" for Bear. A signal that reaches Bear
while no build runs ends Bear by that signal too. On Windows Bear exits
with the build's full exit code, and with `0xC000013A` when no build ran.

**Exit `0` means the output was published.** A build that handles an
interrupt and exits `0` still publishes.

**An interrupted build that does not exit `0` publishes by write mode.**
Merging into the output is the default.
When Ctrl-C or another signal reaches Bear while the build runs:

| Run | Output |
|---|---|
| `bear --overwrite -- <build>` | Replaced with the entries captured so far, a partial database. |
| `bear -- <build>` (merge, the default), output exists | Left as it was. |
| `bear -- <build>` (merge, the default), no output yet | Not written. |
| `bear intercept -- <build>` | Holds the events captured so far. |

Bear prints one warning on standard error that starts with
`bear: warning: the build was interrupted;` and names the case. Run the
build again to get a full database.

**An empty database is not an error, except for `bear check`.** A build,
`bear rewrite` and `bear parse` keep their exit status when the database
comes out empty, and Bear ends the run with one warning that says why:

```
bear: warning: Compilation database is empty: the build ran no compiler that Bear recognizes
```

The same holds for an empty input. A run that appends and keeps earlier
entries does not leave the database empty, so it prints no such warning.
`bear check` exits `1` on an empty database, because there is nothing to
check. See [Fail a CI job when compile_commands.json is
stale](../guides/recipes/ci-check-database.md).

**Bear can fail on its own, independent of the build or the input.** A
configuration file that fails to parse, an invalid combination of flags
(for example directing the compilation database to standard output
while also running a build), or a named input file that does not exist
are all reported before any build runs or any input is read, and all
exit non-zero. An output path that cannot be written (a directory sitting
where the database file should go) is also non-zero, and this one can
surface after the build already succeeded: the build's own outcome does
not change, but Bear's exit code still reports non-zero because it could
not deliver its result.

A missing preload library is not one of these failures, and the
consequence is worth knowing: the dynamic linker ignores a preload target
it cannot open, prints its own warning on standard error, and lets the
build run. The build's own commands are still observed, but the processes
it spawns are not, so a build whose compiler runs under `make` yields an
empty database and an exit status of 0. Success here means the build
succeeded, never that the database is complete. See [Bear produces an
empty compile_commands.json](../guides/recipes/empty-compilation-database.md).

For what to do about a non-zero exit, see
[troubleshooting](../guides/troubleshooting.md).
