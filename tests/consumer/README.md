# Consumer tests

Which compilation database shapes work with which consumer tools, and
which versions of them? This is the consumer kind of test
([Kinds of test](../../.claude/rules/testing.md#kinds-of-test)). It does
not gate Bear. It writes a report, and the maintainer diffs the report
over time.

## What it does

1. `internal/shapes.sh` makes the shapes from `fixture/` with Bear, in
   the dogfooding base image (no new Bear build when the image of HEAD
   exists). The fixture sits at `/fixture` in every container.
2. For each image in `versions.env`, `internal/probe.sh` runs, for each
   shape and each fixture file:
   - `clangd --check --check-locations=false`: where the command came
     from (`cdb`, `inferred`, `fallback`) and the error count;
   - `clang-tidy -p`: `ok`, `fail` (an error), or `skip` (no command
     found, exit 0).
   The tools run from `/tmp`, not from the fixture or the shape folder.
3. `run.sh` joins the results into `results/matrix-<date>.md` and prints
   the diff against the last committed matrix.

Shapes (all from `bear parse sh` on `fixture/build.sh`, unless noted):

| Shape | What | Why |
|---|---|---|
| base | defaults: `arguments`, paths as-is | the reference row |
| command | `write_as: command` | the define with a quoted space must survive |
| file-absolute | `directory` and `file` absolute | Bear needs a non-as-is `directory` for this |
| file-relative | `directory` absolute, `file` relative | |
| canonical | both canonical | `linked/` is a symlink to `vendor/` |
| no-output | `fields.output: false` | |
| missing-entry | no entry for `greet.c` | negative control: must show `inferred` |
| headers | `headers.from: siblings` | `vendor/util.h` must show `cdb`; `include/greet.h` gets no entry (no compiled source beside it) |
| rel-directory | hand-made: file-relative with `directory` relative to the database folder | Bear does not emit it; flips when an LLVM release ships PR #235400, see [no-relative-directory-format](../../specs/rationale/no-relative-directory-format.md) |

Response files are not a shape yet. Each shape is checked in the container
to be what its name says; a failed check is a harness error.

## Run

    tests/consumer/run.sh

Needs rootless Podman on the host. Set `BEAR_IMAGE` to reuse another
`bear-dogfood-base:<sha>` image; by default the image of HEAD is used,
and built when missing. Exit 0 means it ran, 3 a harness error. Commit
the new matrix when it shows something worth keeping.

## Add a version

    tests/consumer/pull-versions.sh            # newest Fedora release
    tests/consumer/pull-versions.sh --rawhide  # also today's rawhide

It appends a pinned line (`NAME=IMAGE@DIGEST`) to `versions.env`. You can
also add a line by hand; any image where `dnf install clang
clang-tools-extra` works will do. Drop the oldest line when that LLVM no
longer matters.

## Read a diff

A row is a shape and a file; a column is a tool image. The header names
the Bear commit and each tool version. A changed cell means a tool, a
tool version or Bear changed how a shape is read. Check the header first:
a new column is a new version, not a regression.

## From a changed cell to a contract

1. Open a task in the task tracker: the shape, the file, the old and the
   new cell, the tool version.
2. If it changes why Bear emits what it emits, record it in a rationale
   entry (`specs/rationale/CLAUDE.md`), citing the matrix.
3. If Bear should emit something else, change the requirement
   (`specs/requirements/CLAUDE.md`); the integration tests follow.
