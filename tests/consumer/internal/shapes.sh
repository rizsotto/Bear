# SPDX-License-Identifier: GPL-3.0-or-later
#
# Makes the database shapes. Runs inside the dogfooding base image, which
# carries Bear at /opt/bear/bin/bear. Mounts: /fixture (read-only), /shapes
# (output). Writes /shapes/<shape>/compile_commands.json and /shapes/order
# (the shape names, one per line, in report order). Exit 3 on any failure.
# POSIX sh.

set -eu

OUT=/shapes
: >"$OUT/order"

fail() {
    printf '[consumer] ERROR: %s\n' "$*" >&2
    exit 3
}

# Bear shapes: one `bear parse sh` run each, with the --set overrides given.
gen() {
    _name="$1"
    shift
    mkdir -p "$OUT/$_name"
    if ! bear parse sh -C /fixture -i /fixture/build.sh \
            -o "$OUT/$_name/compile_commands.json" --overwrite "$@" \
            2>"$OUT/$_name/bear.log"; then
        cat "$OUT/$_name/bear.log" >&2
        fail "shape $_name: bear failed"
    fi
    echo "$_name" >>"$OUT/order"
}

cd /tmp

gen base
gen command --set entry.fields.arguments.write_as=command
# Bear rejects a `file` format other than as-is with an as-is `directory`.
gen file-absolute --set entry.paths.directory=absolute --set entry.paths.file=absolute
gen file-relative --set entry.paths.directory=absolute --set entry.paths.file=relative
gen canonical --set entry.paths.directory=canonical --set entry.paths.file=canonical
gen no-output --set entry.fields.output=false
# Negative control: no entry for greet.c, so clangd must infer its command.
gen missing-entry --set 'filter.sources.exclude=[/fixture/greet.c]'
# Header entries cloned from a compiled source in the same directory.
gen headers --set headers.from=siblings

# Hand-made: a relative `directory`, which Bear does not emit
# (specs/rationale/no-relative-directory-format.md). The file-relative shape
# with each `directory` written relative to the database's folder
# (/shapes/rel-directory), as LLVM PR #235400 reads it. Released tools read
# it against their own working directory, so the row flips when a release
# ships that PR.
mkdir -p "$OUT/rel-directory"
sed -E 's|("directory"[[:space:]]*:[[:space:]]*")/fixture|\1../../fixture|' \
    "$OUT/file-relative/compile_commands.json" \
    >"$OUT/rel-directory/compile_commands.json"
echo rel-directory >>"$OUT/order"

# --- check that each shape is what its name says ---------------------------

DIR='"directory"[[:space:]]*:[[:space:]]*'
FILE='"file"[[:space:]]*:[[:space:]]*'

has() {
    grep -Eq "$2" "$OUT/$1/compile_commands.json" || fail "shape $1: no match for $2"
}
hasnt() {
    ! grep -Eq "$2" "$OUT/$1/compile_commands.json" || fail "shape $1: unexpected match for $2"
}
entries() {
    _n="$(grep -Ec "$FILE" "$OUT/$1/compile_commands.json" || true)"
    [ "$_n" -eq "$2" ] || fail "shape $1: $_n entries, expected $2"
}

for _s in base command file-absolute file-relative canonical no-output rel-directory; do
    entries "$_s" 3
done
entries missing-entry 2
# siblings: include/ has no compiled source, so greet.h gets no entry.
entries headers 4

has base '"arguments"'
has base "$FILE\"main\\.c\""
has base "$DIR\"/fixture/linked\""
has base '"output"'

has command '"command"'
hasnt command '"arguments"'

has file-absolute "$FILE\"/fixture/main\\.c\""
hasnt file-absolute "$FILE\"[^/]"

has file-relative "$DIR\"/fixture\""
hasnt file-relative "$FILE\"/"

has canonical "$DIR\"/fixture/vendor\""
has canonical "$FILE\"/fixture/vendor/util\\.c\""
hasnt canonical 'linked'

hasnt no-output '"output"'

hasnt missing-entry 'greet\.c'

has headers "${FILE}\"[^\"]*util\\.h\""

has rel-directory "$DIR\"\\.\\./\\.\\./fixture\""
has rel-directory "$DIR\"\\.\\./\\.\\./fixture/linked\""
hasnt rel-directory "$DIR\"/"
