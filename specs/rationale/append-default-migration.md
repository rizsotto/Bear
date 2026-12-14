# Appending by default, and why the flag came first

## Context

Bear used to overwrite `compile_commands.json` and accumulate only when
asked. That default had one bad failure mode: a run that produces no
compiler invocations, because the build was already up to date or
because interception failed, replaced a good database with an empty one.
The user lost working data by running the tool successfully.

Flipping a default is a compatibility break, and the scripts it breaks
are those that never named the behavior they depend on: a packaging
script or a CI job that runs Bear plainly and expects a fresh database
each time has no flag to point at. So the flag that names the old
behavior had to exist, be released and reach users before the default
moved. `--overwrite` shipped for that reason. It changed nothing at the
time, which is why the code that parsed it carried a comment saying it
was deliberately not read.

Three naming options were on the table. `--no-append` pairs with the
existing flag, but names the new behavior as the absence of the old one,
which reads backwards once accumulation is the default. `--truncate` is
precise about the file, but no build tool spells it that way and it
suggests a maintenance operation. `--overwrite` is what `compiledb` and
`kubectl` use for the same idea, so it is the spelling a user is most
likely to guess.

## Decision

Appending is the default in every mode that writes a database to a file:
combined, rewrite (semantic) and parse-sh. `--overwrite` is now
load-bearing: it replaces the output and reads nothing from it. The two
flags together stay a usage error, so a contradiction cannot survive the
change.

`--append` stays accepted forever and does nothing beyond naming the
default, so a script that never adapted keeps working. There is no short
form for `--overwrite`: `-o` is the output path.

Three cases are outside the default:

- Standard output. A stream cannot be merged into, so the default never
  picks it. An explicit `--append` with it stays an error.
- Intercept mode. It writes events, never merges, and has no default to
  flip.
- Rewriting a database in place, where the output is also an input. The
  old output is not merged in. That case is decided with the in-place
  work and needs no overwrite flag.

The existing database being absent is not worth a message, so the old
warning for it is gone. A run that merges and adds nothing logs one
info-level line with the file and the number of entries kept, so a user
who expected new entries can find out why. It stays quiet at the default
log level: an empty incremental build is normal.

## Consequences

A script is forward-compatible if it names what it means, and only the
invocations that relied on the unnamed default change.

Accumulating has a cost: the merge drops an existing entry only when its
source file is missing. An entry whose file still exists stays, even when
the build no longer compiles it, and a second build directory gives two
entries per file under the default duplicate match. Only an overwriting
run clears them. Dropping entries by any other test would need a rule
for what "still part of the build" means, and Bear cannot know that.

That makes the existence filter a hard dependency of the flip. Without
it, entries for deleted files would pile up forever. It ships on by
default ([missing-source-filter-default-on](missing-source-filter-default-on.md)).

The interrupted-build rule moves with the default: a plain Ctrl-C now
keeps the database ([interrupted-build-and-output-mode](interrupted-build-and-output-mode.md)).

## References

- [output-append](../requirements/output-append.md), the requirement this supports
- [output-missing-source-filter](../requirements/output-missing-source-filter.md), the prune that makes accumulating safe
- [output-json-compilation-database](../requirements/output-json-compilation-database.md), standard output is exempt
- [missing-source-filter-default-on](missing-source-filter-default-on.md), the filter the flip depends on
- [interrupted-build-and-output-mode](interrupted-build-and-output-mode.md), what an interrupt does to the database
- [cli-and-config-design](cli-and-config-design.md), the wider CLI and configuration rules
