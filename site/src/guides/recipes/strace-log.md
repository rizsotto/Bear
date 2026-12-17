<!-- Diataxis type: how-to -->

# Generate compile_commands.json from an strace log

Record the build with `strace`, then give the log to `bear parse strace`:

```sh
strace -f -v -s 65535 -y -o build.log \
  -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork \
  make
bear parse strace -i build.log
```

Use this when the preload library cannot see the compiler: a statically
linked tool, a setuid program, or a build that scrubs the environment.
strace runs on Linux only, but Bear reads the log on any host. Run
`bear parse strace` from the directory the build started in, or pass `-C`
with that directory. The log does not hold it, and from another directory
the database comes out empty, because Bear looks for the sources in the
wrong place. See [Command-line
options](../../reference/command-line.md#bear-parse-strace) for the
flags.

Each strace option closes off one way the log comes up short:

- `-f` follows the child processes. Without it only `make` is recorded.
- `-v` prints the whole environment of each exec. Without it Bear warns
  that the log holds no environment, and flags that come from variables
  such as `CPATH` are missing.
- `-s 65535` stops strace from cutting long strings. The default cuts at
  32 characters, which also cuts the environment.
- `-y` prints the path behind a file descriptor, so a `fchdir` can be
  followed.
- `-e trace=...` keeps the log small. The `clone` family lets Bear know
  which process is the parent, and `chdir` and `fchdir` give each
  process its working directory.

## A skipped exec

An exec whose arguments strace shortened (shown with `...`) is skipped,
because an entry with a cut path would be wrong. Bear names each such
line, then prints one warning that counts them and repeats the strace
command above. Record again with that command.

A variable that strace cut short is left out, and the exec stays. Bear
warns when the variable matters to the build, as `CPATH` does.

## When nothing comes out

The run fails when the log holds no exec, or when every exec was skipped.

A database that comes out empty with a log full of execs has one of two
causes. The first is running `bear parse strace` from another directory
than the build started in: pass the build's start directory with `-C`.
The second is a log from another machine, whose sources are not on this
one: pass the directory as it was there with `-C`, and add
`--no-local-lookups`. See [Bear produces an empty
compile_commands.json](empty-compilation-database.md) for other causes.

Back to the [recipe index](index.md). For a build you can run under
Bear's own interception, see [Generate compile_commands.json for a
Makefile project](compile-commands-for-makefile.md).
