# SPDX-License-Identifier: GPL-3.0-or-later
#
# Runs the consumer tools on every shape. Runs inside a tool image.
# Mounts: /fixture and /shapes (read-only), /out (output). Writes
#   /out/versions.txt  clangd and clang-tidy version lines
#   /out/cells.tsv     shape, file, clangd provenance, clangd errors, tidy
# The tools run from /tmp, a folder that is neither the fixture nor a shape,
# as an editor or a CI step would. POSIX sh.

set -eu

FILES="main.c greet.c linked/util.c vendor/util.c include/greet.h vendor/util.h"
LOG=/tmp/probe.log

# The one place that reads clangd's log. Prints "<provenance> <errors>":
# provenance is cdb, inferred, fallback or none; errors is the count from
# the last line, or ? when clangd did not finish.
clangd_classify() {
    if grep -q 'Compile command from CDB is:' "$1"; then
        _prov=cdb
    elif grep -q 'Compile command inferred from' "$1"; then
        _prov=inferred
    elif grep -q 'Generic fallback' "$1"; then
        _prov=fallback
    else
        _prov=none
    fi
    _errs="$(sed -n 's/.*All checks completed, \([0-9]*\) errors.*/\1/p' "$1" | tail -n 1)"
    printf '%s %s\n' "$_prov" "${_errs:-?}"
}

{
    clangd --version | head -n 1
    printf 'clang-tidy %s\n' "$(clang-tidy --version | sed -n 's/.*LLVM version \([^ ]*\).*/\1/p' | head -n 1)"
} >/out/versions.txt

cd /tmp
: >/out/cells.tsv
for _shape in $(cat /shapes/order); do
    _dir="/shapes/$_shape"
    for _file in $FILES; do
        clangd --check="/fixture/$_file" --compile-commands-dir="$_dir" \
            --check-locations=false >"$LOG" 2>&1 || true
        set -- $(clangd_classify "$LOG")
        _prov="$1"
        _errs="$2"

        # skip: clang-tidy found no command for the file and exits 0.
        if clang-tidy --checks='-*,bugprone-assert-side-effect' --allow-no-checks \
                -p "$_dir" "/fixture/$_file" >"$LOG" 2>&1 \
                && ! grep -q ': error:' "$LOG"; then
            if grep -q 'Compile command not found' "$LOG"; then
                _tidy=skip
            else
                _tidy=ok
            fi
        else
            _tidy=fail
        fi

        printf '%s\t%s\t%s\t%s\t%s\n' "$_shape" "$_file" "$_prov" "$_errs" "$_tidy" >>/out/cells.tsv
    done
done
