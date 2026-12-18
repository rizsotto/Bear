# Read a tracer's log with `bear parse <FORMAT>` instead of adding ptrace

## Context

This is the 5.0 design. The linked requirements describe the current
behavior until the change that moves each one lands.

The preload mechanism cannot see some execs: statically linked
binaries, setuid and setgid programs where the loader drops
`LD_PRELOAD`, builds that scrub the environment, and static Go or Rust
toolchains that run a C compiler. A ptrace interception mechanism would
reach them. The competition is `strace -f -e trace=execve` piped
through a parser.

Options considered:

- A ptrace interception mechanism. Rejected: Bear would own tracer
  code. It must follow the process tree through fork, vfork, clone and
  exec, recover argv and cwd at each exec, keep up with `make -j`, and
  detach cleanly on a crash. It is Linux only. It is possibly larger
  than everything else combined, and needs a spike first. It also
  competes for time with `rewrite`, remap and `-MJ`, which serve people
  who do not run Bear today.
- Read the log of a tracer the user runs. Chosen: it reaches the same
  tail. This is how `parse-sh` already reads shell text. Bear owns a
  parser, not a tracer, and adds no interception mechanism.

`parse` is its own verb, apart from `rewrite`: `rewrite` reads
structured data and sniffs it, while `parse` reads text another tool
printed. A log also needs `-C`, to know where the build started.

The command takes the log format as a required word:
`bear parse sh`, `bear parse strace`. Options considered:

- Sniff the format. Rejected: an strace log read as shell text gives
  garbage, not an error. Shell text cannot be sniffed at all.
- A `--from FORMAT` flag with a default. Rejected: a default hides
  which parser ran. Without a default it is only a word with more
  typing.

The 4.x `parse-sh` command is removed. It gives a usage error that
names `parse sh`
([removed-run-mode-names](removed-run-mode-names.md)).

## Decision

Bear does not add ptrace. `bear parse <FORMAT>` reads the log of a
tool the user ran, and the format word is required. There is no
sniffing and no `--from` flag. `parse-sh` is removed.

## Consequences

- Each format has its own flags and `--help`.
- A new format, such as `dtrace` if its spike passes, is a new word
  in the same slot. It needs no new verb and no new interception
  mechanism.
- The user records the build with a tracer first. That is one more
  step than interception, and the price of owning no tracer.
- Revisit if tracer logs prove unusable in practice.

## References

- [input-shell-text](../requirements/input-shell-text.md), the contract of the `sh` format
- [input-compilation-database](../requirements/input-compilation-database.md), the structured input `rewrite` tells apart
- [parse-sh-producer](parse-sh-producer.md), why the shell-text parser exists
- [removed-run-mode-names](removed-run-mode-names.md), why `parse-sh` is removed
