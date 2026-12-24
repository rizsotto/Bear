# Consumer tests

Which compilation database shapes work with which consumer tools, and
which versions of them? This is the consumer kind of test
([Kinds of test](../../.claude/rules/testing.md#kinds-of-test)). It does
not gate Bear. It writes a report, and the maintainer diffs the report
over time.

The databases come from committed templates, not from Bear. So the matrix
changes only when a tool version (or a template) changes, never because
Bear's output changed, and a run needs neither Bear nor cargo.

## What it does

1. `internal/render.sh` renders every shape from `templates/` into a
   `compile_commands.json`, then checks that each one has the properties
   its row asks for (entry count, `arguments` or `command`, `output`,
   header entries, the left-out entry, the define with a quoted space,
   the path formats of `directory`, `file`, `output` and the source
   argument, and that every entry's folder and file resolve). A failed check is a harness error (exit 3). It
   runs in the first tool image. The fixture sits at `/fixture` in every
   container. It also writes the list of files to probe: every entry's
   file as compiled, then every `.c` and `.h` of the fixture by its real
   path.
2. For each image in `versions.env`, `internal/probe.sh` runs, for each
   shape and each file in that list:
   - `clangd --check --check-locations=false`: where the command came
     from (`cdb`, `inferred`, `fallback`, or `none` when clangd gave no
     answer) and the error count;
   - `clang-tidy -p`: `ok`, `fail` (an error), or `skip` (no command
     found, exit 0).
   The tools run from `/tmp/a/b/c`, not from the fixture or the shape
   folder. It is deep enough that a relative `directory` resolved against
   it points nowhere, while resolved against the database folder it
   points at the fixture.
3. `run.sh` joins the results into `results/matrix-<date>.md` and prints
   the diff against the last committed matrix.

## Templates

`templates/entries` has one line per compilation of the fixture: id,
kind (`source` or `header`), dir (under the fixture root), file, output,
and the command, shell-quoted, with `{file}` and `{output}` where those
paths go:

    greet  | source | .      | greet.c | greet.o | /usr/bin/clang -c -Iinclude '-DGREETING="hello world"' -o {output} {file}

The quoting is written out, not computed. For `command` the renderer
writes the line as is; for `arguments` the shell splits it (`eval`).

`templates/shapes` has one line per shape: name, directory format
(`abs`, `canonical`, `reldb`), file format (`asis`, `abs`, `canonical`),
form (`arguments`, `command`), output (`yes`, `no`), headers (`yes`,
`no`), an entry id to drop (or `-`), the `bear parse sh` options that make
it (`default`, or `-` when Bear cannot), and why the row exists:

    missing-entry          | abs       | asis      | arguments | yes | no  | greet | --set filter.sources.exclude=[/fixture/greet.c] | negative control: greet.c must show inferred

The file format applies to `file`, `output` and the `{file}` and
`{output}` places in the command, as Bear does. `canonical` resolves
symlinks like realpath; a path that does not exist (an output, here)
stays as is. `reldb` writes `directory` relative to the database's
folder. The shape list and the matrix legend name each shape and whether
Bear can write it.

Shapes Bear cannot write are rows like any other: `rel-directory` (Bear
does not emit a relative `directory`; it flips when an LLVM release ships
PR #235400, see
[no-relative-directory-format](../../specs/rationale/no-relative-directory-format.md)),
and the path format pairs Bear's configuration check rejects
(`dir-canonical-file-abs`, `dir-abs-file-canonical`). There is no
file-relative shape: the fixture's files are already relative to their
directory, so it would equal `base`. Response files are not a shape yet.
Nothing checks that Bear still rejects the `-` shapes; their "why" says
what was true when the row was added.

### Add a shape

1. Add a line to `templates/shapes`. If it needs a new property (a new
   path format, a new field), add a column value and its case in
   `internal/render.sh`, in both the renderer and the checks.
2. If it needs a new compilation, add a line to `templates/entries` and
   to `fixture/build.sh`, and the files to `fixture/`. The probed files
   follow from the entries and the fixture; there is no second list.
   The command may use only letters, digits, space and `'"=/._+:,@%-`
   (it goes through `eval`).
3. Run `run.sh`. If Bear can write the shape, also run `regen.sh`.

## Drift guard

    tests/consumer/regen.sh

For each shape with Bear options, it renders the template and runs
`bear parse sh` on `fixture/build.sh` with those options. The diff runs
in the first tool image; the host prints the diff files. Exit 0 means the same, 1 means a difference, 3 a harness error. It
never rewrites the templates: if Bear changed on purpose, edit the
templates by hand. Only this script uses Bear. It needs the dogfooding
base image of HEAD (`bear-dogfood-base:<sha>`, built by the dogfooding
tests), or set `BEAR_IMAGE` to another image with `bear` on PATH.

## Run

    tests/consumer/run.sh

Needs rootless Podman on the host. Exit 0 means it ran, 3 a harness
error. Tool images are tagged
`bear-consumer-<name>:<digest>-<Containerfile hash>` and built when
missing, so editing `tools/Containerfile` rebuilds them. Commit the new matrix when it shows something worth keeping.

## Add a version

    tests/consumer/pull-versions.sh            # newest Fedora release
    tests/consumer/pull-versions.sh --rawhide  # also today's rawhide

It appends a pinned line (`NAME=IMAGE@DIGEST`) to `versions.env`. You can
also add a line by hand; any image where `dnf install clang
clang-tools-extra` works will do. Drop the oldest line when that LLVM no
longer matters.

## Read a diff

A row is a shape and a file; a column is a tool image. The header names
the harness commit (and whether tests/consumer was dirty) and each tool
version. A changed cell means a tool version or a template changed how a
shape is read. Check the header first: a new column is a new version, not
a regression.

## From a changed cell to a contract

1. Open a task in the task tracker: the shape, the file, the old and the
   new cell, the tool version.
2. If it changes why Bear emits what it emits, record it in a rationale
   entry (`specs/rationale/CLAUDE.md`), citing the matrix.
3. If Bear should emit something else, change the requirement
   (`specs/requirements/CLAUDE.md`); the integration tests follow.
