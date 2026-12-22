# SPDX-License-Identifier: GPL-3.0-or-later
#
# check_append: the check-and-append test (dogfood-check-append), run INSIDE
# the build container right after the capture, while the tree is still there.
# run.sh reads this file into the in-container script, after two hooks it
# defines from capture_cmd, so this file never spells Bear's command line:
#
#   c1_check DB    run `bear check` on DB (exit 0 clean, 3 findings)
#   c1_rerun       rerun the wrapped build, appending to /out/c1-rerun.json
#
# Steps, each on a copy so the capture the main gate reads is never touched:
#   1. `bear check` on the fresh database must report no findings.
#   2. A no-op rebuild, appending to a copy, must leave it equivalent.
#   3. Drop the first entry from a copy, touch its source, rebuild, appending
#      to the copy: Bear must add the recompiled entry back, so the copy is
#      equivalent to the capture again. The entry's output must be rebuilt
#      (else nothing was tested: INCONCLUSIVE, whatever the comparison said).
#
# Arguments: $1 cdb-compare path, $2 the capture, $3 result file.
# Writes a line per step and a `check-append: ...` tally to $3.
# Return: 0 PASS, 1 FAIL, 2 INCONCLUSIVE, 3 ERROR (the worst step wins, FAIL
# over ERROR over INCONCLUSIVE).

check_append() {
    _ca_compare="$1"
    _ca_cdb="$2"
    _ca_out="$3"
    _ca_first=/out/c1-first.json
    _ca_rerun=/out/c1-rerun.json
    _ca_log=/out/c1-build.log
    _ca_worst=0
    : >"$_ca_out"
    : >"$_ca_log"
    cp "$_ca_cdb" "$_ca_first"

    # 1. check on the fresh database.
    c1_check "$_ca_first" >>"$_ca_out" 2>&1
    _ca_rc=$?
    case "$_ca_rc" in
        0) _ca_check=ok; printf 'check: no findings\n' >>"$_ca_out" ;;
        3) _ca_check=FAIL; _ca_note 1; printf 'check: FAIL - findings on a database Bear just wrote\n' >>"$_ca_out" ;;
        *) _ca_check=ERROR; _ca_note 3; printf 'check: ERROR - bear check exited %s\n' "$_ca_rc" >>"$_ca_out" ;;
    esac

    # 2. No-op rebuild, appending.
    cp "$_ca_first" "$_ca_rerun"
    _ca_noop="$(_ca_rebuild_and_compare no-op)"

    # 3. Drop the first entry from the copy, touch its source, rebuild,
    # appending: Bear must add the recompiled entry back. The picker reads the
    # JSON, so Bear's layout does not matter. Nothing to pick gives ERROR.
    _ca_pick="$(python3 -I -c '
import json, os, sys
for e in json.load(open(sys.argv[1])):
    if all(isinstance(e.get(k), str) and e[k] for k in ("directory", "file", "output")):
        d = e["directory"]
        print(d)
        print(os.path.join(d, e["file"]))
        print(os.path.join(d, e["output"]))
        break
' "$_ca_first" 2>>"$_ca_out")"
    _ca_dir="$(printf '%s\n' "$_ca_pick" | sed -n 1p)"
    _ca_file="$(printf '%s\n' "$_ca_pick" | sed -n 2p)"
    _ca_obj="$(printf '%s\n' "$_ca_pick" | sed -n 3p)"
    if [ -z "$_ca_dir" ] || [ ! -f "$_ca_file" ] || [ -z "$_ca_obj" ]; then
        _ca_touch=ERROR; _ca_note 3
        printf 'touch: ERROR - could not pick a source and output from the first entry (dir=%s file=%s output=%s)\n' \
            "$_ca_dir" "$_ca_file" "$_ca_obj" >>"$_ca_out"
    else
        python3 -I -c '
import json, os, sys
d, f = sys.argv[3], sys.argv[4]
db = json.load(open(sys.argv[1]))
keep = [e for e in db if not (e.get("directory") == d and os.path.join(d, e.get("file", "")) == f)]
json.dump(keep, open(sys.argv[2], "w"), indent=2)
' "$_ca_first" "$_ca_rerun" "$_ca_dir" "$_ca_file" >>"$_ca_out" 2>&1
        _ca_rc=$?
        if [ "$_ca_rc" -eq 0 ]; then
            "$_ca_compare" compare "$_ca_first" "$_ca_rerun" >/dev/null 2>&1
            _ca_rc=$?
        fi
        if [ "$_ca_rc" -ne 1 ]; then
            _ca_touch=ERROR; _ca_note 3
            printf 'touch: ERROR - could not drop the entry for %s\n' "$_ca_file" >>"$_ca_out"
        else
            # Make the source strictly newer than every output (1 s mtime steps).
            sleep 1
            touch "$_ca_file"
            touch /out/c1-marker
            _ca_touch="$(_ca_rebuild_and_compare touch)"
            if { [ "$_ca_touch" = ok ] || [ "$_ca_touch" = FAIL ]; } && [ -z "$(find "$_ca_obj" -newer /out/c1-marker 2>/dev/null)" ]; then
                _ca_touch=INCONCLUSIVE
                printf 'touch: INCONCLUSIVE - %s was not rebuilt after touching %s\n' "$_ca_obj" "$_ca_file" >>"$_ca_out"
            fi
        fi
    fi
    for _ca_s in "$_ca_noop" "$_ca_touch"; do
        case "$_ca_s" in FAIL) _ca_note 1 ;; ERROR) _ca_note 3 ;; INCONCLUSIVE) _ca_note 2 ;; esac
    done

    printf 'check-append: check=%s no-op=%s touch=%s\n' "$_ca_check" "$_ca_noop" "$_ca_touch" >>"$_ca_out"
    return "$_ca_worst"
}

# Rebuild into /out/c1-rerun.json (a copy of the first capture, or of it minus
# one entry) and compare it with the first capture. Prints ok, FAIL, ERROR or
# INCONCLUSIVE on stdout; details go to the result file.
_ca_rebuild_and_compare() {
    printf '== %s rebuild ==\n' "$1" >>"$_ca_log"
    ( c1_rerun ) >>"$_ca_log" 2>&1
    _cr_rc=$?
    if [ "$_cr_rc" -ne 0 ]; then
        printf '%s: INCONCLUSIVE - the rebuild exited %s (see /out/c1-build.log)\n' "$1" "$_cr_rc" >>"$_ca_out"
        echo INCONCLUSIVE
        return
    fi
    "$_ca_compare" compare "$_ca_first" "$_ca_rerun" >>"$_ca_out" 2>&1
    _cr_rc=$?
    case "$_cr_rc" in
        0) printf '%s: equivalent after appending\n' "$1" >>"$_ca_out"; echo ok ;;
        1) printf '%s: FAIL - the database changed after a rebuild with append\n' "$1" >>"$_ca_out"; echo FAIL ;;
        *) printf '%s: ERROR - cdb-compare exited %s\n' "$1" "$_cr_rc" >>"$_ca_out"; echo ERROR ;;
    esac
}

# Keep the worst return code seen: FAIL(1) > ERROR(3) > INCONCLUSIVE(2) > PASS(0).
_ca_note() {
    _cn_rank() { case "$1" in 1) echo 3 ;; 3) echo 2 ;; 2) echo 1 ;; *) echo 0 ;; esac; }
    if [ "$(_cn_rank "$1")" -gt "$(_cn_rank "$_ca_worst")" ]; then _ca_worst="$1"; fi
}
