# SPDX-License-Identifier: GPL-3.0-or-later
#
# Renders the database shapes from the templates, then checks that each
# shape has the properties its row asks for. Runs inside a container.
#
# Usage: sh render.sh TEMPLATES ROOT OUT
#   TEMPLATES  folder with `entries` and `shapes` (see their headers)
#   ROOT       the fixture root, absolute (the "dir" column is under it)
#   OUT        output folder
#
# Writes OUT/<shape>/compile_commands.json in Bear's layout, OUT/order (the
# shape names in report order) and OUT/shapes.tsv (name, Bear makes it:
# yes or no, why). Exit 3 on any failure. POSIX sh.

set -eu

TEMPLATES="$1"
ROOT="$2"
OUT="$3"

fail() {
    printf '[consumer] ERROR: %s\n' "$*" >&2
    exit 3
}

trim() {
    _t="$1"
    _t="${_t#"${_t%%[![:space:]]*}"}"
    _t="${_t%"${_t##*[![:space:]]}"}"
    printf '%s' "$_t"
}

# Template lines without comments and blank lines.
rows() {
    grep -v -e '^#' -e '^[[:space:]]*$' "$1"
}

json_string() {
    printf '"%s"' "$(printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g')"
}

canonical_dir() {
    (cd "$1" && pwd -P) || fail "cannot resolve $1"
}

# A path relative to folder $1 for absolute path $2. Assumes the two share
# no leading component, which holds for the containers' /shapes and
# /fixture (checked below).
relative_to() {
    _up=""
    _rest="${1#/}"
    while [ -n "$_rest" ]; do
        _up="../$_up"
        case "$_rest" in */*) _rest="${_rest#*/}" ;; *) _rest="" ;; esac
    done
    printf '%s%s' "$_up" "${2#/}"
}

[ "${OUT#/}" != "$OUT" ] && [ "${ROOT#/}" != "$ROOT" ] || fail "ROOT and OUT must be absolute"
_top_out="${OUT#/}"; _top_out="${_top_out%%/*}"
_top_root="${ROOT#/}"; _top_root="${_top_root%%/*}"
[ "$_top_out" != "$_top_root" ] || fail "ROOT and OUT must not share a top folder"

# A path in a file format: asis, abs (under dir $2), or canonical (its
# folder with symlinks resolved; a symlinked file itself is not resolved,
# and a path that does not exist, such as an output not built here, stays
# as is, which is also what Bear writes).
path_as() {
    case "$1" in
        asis) printf '%s' "$3" ;;
        abs) printf '%s/%s' "$2" "$3" ;;
        canonical)
            if [ -e "$2/$3" ]; then
                printf '%s/%s' "$(canonical_dir "$(dirname "$2/$3")")" "$(basename "$3")"
            else
                printf '%s' "$3"
            fi ;;
        *) fail "unknown file format: $1" ;;
    esac
}

# Replaces every $2 in $1 with $3.
subst() {
    _s="$1"; _r=""
    while :; do
        case "$_s" in
            *"$2"*) _r="$_r${_s%%"$2"*}$3"; _s="${_s#*"$2"}" ;;
            *) break ;;
        esac
    done
    printf '%s%s' "$_r" "$_s"
}

# Writes one entry as a JSON object. Arguments: the shape's columns
# (dir file form output, the database folder) then the entry's (dir file
# output command). The file format applies to "file", "output" and their
# {file} and {output} places in the command, as Bear does.
entry() {
    _sdir="$1"; _sfile="$2"; _form="$3"; _sout="$4"; _db="$5"
    _edir="$6"; _efile="$7"; _eout="$8"; _cmd="$9"

    if [ "$_edir" = . ]; then _abs="$ROOT"; else _abs="$ROOT/$_edir"; fi
    case "$_sdir" in
        abs) _d="$_abs" ;;
        canonical) _d="$(canonical_dir "$_abs")" ;;
        reldb) _d="$(relative_to "$_db" "$_abs")" ;;
        *) fail "unknown directory format: $_sdir" ;;
    esac
    [ -f "$_abs/$_efile" ] || fail "entry file missing: $_abs/$_efile"
    _f="$(path_as "$_sfile" "$_abs" "$_efile")"
    case "$_cmd" in *'{file}'*) ;; *) fail "entry $_efile: no {file} in the command" ;; esac
    _cmd="$(subst "$_cmd" '{file}' "$_f")"
    _o=""
    if [ "$_eout" != - ]; then
        _o="$(path_as "$_sfile" "$_abs" "$_eout")"
        _cmd="$(subst "$_cmd" '{output}' "$_o")"
    fi
    case "$_f$_o" in *[[:space:]\'\"\\]*) fail "entry $_efile: a path needs quoting" ;; esac
    case "$_cmd" in *'{'*'}'*) fail "entry $_efile: a place is left in the command" ;; esac
    # The command goes through eval below: allow only plain characters, so
    # no expansion, substitution, redirection or field separator can hide.
    case "$_cmd" in
        *[!A-Za-z0-9\ \'\"=/._+:,@%-]*) fail "entry $_efile: a character outside the allowed set" ;;
    esac

    printf '  {\n    "file": %s,\n' "$(json_string "$_f")"
    case "$_form" in
        command)
            printf '    "command": %s,\n' "$(json_string "$_cmd")" ;;
        arguments)
            set -f
            eval "set -- $_cmd"
            set +f
            printf '    "arguments": [\n'
            while [ "$#" -gt 0 ]; do
                printf '      %s' "$(json_string "$1")"
                shift
                if [ "$#" -gt 0 ]; then printf ',\n'; else printf '\n'; fi
            done
            printf '    ],\n' ;;
        *) fail "unknown form: $_form" ;;
    esac
    if [ "$_sout" = yes ] && [ "$_eout" != - ]; then
        printf '    "directory": %s,\n' "$(json_string "$_d")"
        printf '    "output": %s\n' "$(json_string "$_o")"
    else
        printf '    "directory": %s\n' "$(json_string "$_d")"
    fi
    printf '  }'
}

# --- render -----------------------------------------------------------------

: >"$OUT/order"
: >"$OUT/shapes.tsv"
rows "$TEMPLATES/shapes" >"$OUT/shapes.rows"
rows "$TEMPLATES/entries" >"$OUT/entries.rows"

while IFS='|' read -r _name _sdir _sfile _form _sout _hdr _drop _bear _why; do
    _name="$(trim "$_name")"; _sdir="$(trim "$_sdir")"; _sfile="$(trim "$_sfile")"
    _form="$(trim "$_form")"; _sout="$(trim "$_sout")"; _hdr="$(trim "$_hdr")"
    _drop="$(trim "$_drop")"; _bear="$(trim "$_bear")"; _why="$(trim "$_why")"
    [ -n "$_why" ] || fail "shape $_name: too few columns"
    _db="$OUT/$_name"
    mkdir -p "$_db"
    {
        printf '['
        _sep='\n'
        while IFS='|' read -r _id _kind _edir _efile _eout _cmd; do
            _id="$(trim "$_id")"; _kind="$(trim "$_kind")"; _edir="$(trim "$_edir")"
            _efile="$(trim "$_efile")"; _eout="$(trim "$_eout")"; _cmd="$(trim "$_cmd")"
            [ -n "$_cmd" ] || fail "entry $_id: too few columns"
            [ "$_id" != "$_drop" ] || continue
            case "$_kind" in
                source) ;;
                header) [ "$_hdr" = yes ] || continue ;;
                *) fail "entry $_id: unknown kind $_kind" ;;
            esac
            printf "$_sep"
            entry "$_sdir" "$_sfile" "$_form" "$_sout" "$_db" "$_edir" "$_efile" "$_eout" "$_cmd"
            _sep=',\n'
        done <"$OUT/entries.rows"
        printf '\n]'
    } >"$_db/compile_commands.json"
    echo "$_name" >>"$OUT/order"
    if [ "$_bear" = - ]; then _made=no; else _made=yes; fi
    printf '%s\t%s\t%s\n' "$_name" "$_made" "$_why" >>"$OUT/shapes.tsv"
done <"$OUT/shapes.rows"

# --- the files to probe -----------------------------------------------------
#
# Every entry's file as compiled (through a symlink, too), then every C
# source and header of the fixture by its real path. probe.sh reads it.

while IFS='|' read -r _id _kind _edir _efile _rest; do
    _edir="$(trim "$_edir")"; _efile="$(trim "$_efile")"
    if [ "$_edir" = . ]; then echo "$_efile"; else echo "$_edir/$_efile"; fi
done <"$OUT/entries.rows" >"$OUT/files.tmp"
(cd "$ROOT" && find . -type f \( -name '*.c' -o -name '*.h' \) | sed 's|^\./||' | sort) >>"$OUT/files.tmp"
awk '!seen[$0]++' "$OUT/files.tmp" >"$OUT/files"
rm -f "$OUT/files.tmp"

# --- check that each shape has the properties its row asks for -------------
#
# These read the written JSON, not the template, so a renderer bug fails
# here. Every check has something to find: a shape where a check could
# pass on an empty file fails the entry count first.

count() {
    grep -c -e "$2" "$1" || true
}

# A folder with symlinks resolved, or empty when it does not exist.
real_dir() {
    (cd "$1" 2>/dev/null && pwd -P) || true
}

# Path $2 in file format $1, resolved against folder $3: fails the shape
# unless the format holds.
check_path() {
    _p="$2"
    case "$_p" in /*) _pa="$_p" ;; *) _pa="$3/$_p" ;; esac
    case "$1" in
        asis)
            case "$_p" in /*) fail "shape $_shape: $_p is absolute" ;; esac ;;
        abs)
            case "$_p" in "$ROOT"/*) ;; *) fail "shape $_shape: $_p is not under $ROOT" ;; esac ;;
        canonical)
            if [ -e "$_pa" ]; then
                case "$_p" in /*) ;; *) fail "shape $_shape: $_p is not absolute" ;; esac
                [ "$(real_dir "$(dirname "$_p")")" = "$(dirname "$_p")" ] \
                    || fail "shape $_shape: $_p keeps a symlink"
            else
                case "$_p" in /*) fail "shape $_shape: $_p does not exist, so must stay as is" ;; esac
            fi ;;
    esac
}

while IFS='|' read -r _shape _sdir _sfile _form _sout _hdr _drop _rest; do
    _shape="$(trim "$_shape")"; _sdir="$(trim "$_sdir")"; _sfile="$(trim "$_sfile")"
    _form="$(trim "$_form")"; _sout="$(trim "$_sout")"; _hdr="$(trim "$_hdr")"
    _drop="$(trim "$_drop")"
    _db="$OUT/$_shape"
    _cdb="$_db/compile_commands.json"

    # Expected counts, from the entries table.
    _want=0; _want_out=0; _want_hdr=0; _want_def=0; _linked=0; _dropped_file=""
    : >"$_db.dirs"
    while IFS='|' read -r _id _kind _edir _efile _eout _cmd; do
        _id="$(trim "$_id")"; _kind="$(trim "$_kind")"; _edir="$(trim "$_edir")"
        _efile="$(trim "$_efile")"; _eout="$(trim "$_eout")"
        if [ "$_id" = "$_drop" ]; then _dropped_file="$_efile"; continue; fi
        [ "$_kind" = source ] || [ "$_hdr" = yes ] || continue
        _want=$((_want + 1))
        if [ "$_edir" = . ]; then real_dir "$ROOT"; else real_dir "$ROOT/$_edir"; fi >>"$_db.dirs"
        [ "$_kind" = header ] && _want_hdr=$((_want_hdr + 1))
        [ "$_eout" != - ] && [ "$_sout" = yes ] && _want_out=$((_want_out + 1))
        [ -L "$ROOT/$_edir" ] && _linked=$((_linked + 1))
        case "$_cmd" in *"'-D"*' '*"'"*) _want_def=$((_want_def + 1)) ;; esac
    done <"$OUT/entries.rows"
    [ "$_drop" = - ] || [ -n "$_dropped_file" ] || fail "shape $_shape: drop names no entry: $_drop"
    [ "$_want" -gt 0 ] || fail "shape $_shape: no entries"
    [ "$_hdr" = no ] || [ "$_want_hdr" -gt 0 ] || fail "shape $_shape: headers=yes, but entries has no header"
    [ "$_linked" -gt 0 ] || fail "shape $_shape: no entry under a symlink, so path formats are not told apart"

    # Whole-file counts.
    _n="$(count "$_cdb" '"file": ')"
    [ "$_n" -eq "$_want" ] || fail "shape $_shape: $_n entries, expected $_want"
    case "$_form" in
        arguments)
            [ "$(count "$_cdb" '"arguments": \[')" -eq "$_want" ] || fail "shape $_shape: not all entries have arguments"
            [ "$(count "$_cdb" '"command": ')" -eq 0 ] || fail "shape $_shape: has command"
            # The define with a quoted space is one element.
            _def="$(count "$_cdb" '^      "-D[^"]*\\"[^"]* [^"]*\\"",\{0,1\}$')" ;;
        command)
            [ "$(count "$_cdb" '"command": ')" -eq "$_want" ] || fail "shape $_shape: not all entries have command"
            [ "$(count "$_cdb" '"arguments": ')" -eq 0 ] || fail "shape $_shape: has arguments"
            _def="$(count "$_cdb" "'-D[^']*\\\\\"[^']* [^']*\\\\\"'")" ;;
    esac
    [ "$_def" -eq "$_want_def" ] || fail "shape $_shape: $_def defines with a quoted space, expected $_want_def"
    _o="$(count "$_cdb" '"output": ')"
    [ "$_o" -eq "$_want_out" ] || fail "shape $_shape: $_o output fields, expected $_want_out"
    _h="$(count "$_cdb" '"file": "[^"]*\.h"')"
    [ "$_h" -eq "$_want_hdr" ] || fail "shape $_shape: $_h header entries, expected $_want_hdr"
    if [ -n "$_dropped_file" ]; then
        [ "$(count "$_cdb" "\"file\": \"\\([^\"]*/\\)\\{0,1\\}$_dropped_file\"")" -eq 0 ] \
            || fail "shape $_shape: dropped $_dropped_file is still there"
    fi

    # Per entry: directory, file, output (or -), and whether the file is
    # one of the command's words. Read from the written JSON.
    awk '
        function val(s) { sub(/^[^:]*: "/, "", s); sub(/",?$/, "", s); return s }
        /^  \{/ { d = ""; f = ""; o = "-"; n = 0; inargs = 0; cmd = "" }
        inargs && /^    \]/ { inargs = 0; next }
        inargs { a = $0; sub(/^ *"/, "", a); sub(/",?$/, "", a); args[++n] = a; next }
        /^    "arguments": \[/ { inargs = 1; next }
        /^    "command": / { cmd = val($0); n = split(cmd, args, " ") }
        /^    "directory": / { d = val($0) }
        /^    "file": / { f = val($0) }
        /^    "output": / { o = val($0) }
        /^  \}/ {
            src = "no"
            for (i = 1; i <= n; i++) if (args[i] == f) src = "yes"
            printf "%s\t%s\t%s\t%s\n", d, f, o, src
        }' "$_cdb" >"$_db.entries"
    [ "$(wc -l <"$_db.entries")" -eq "$_want" ] || fail "shape $_shape: cannot read entries back"
    _symlinked=0; _fsym=0
    while IFS="$(printf '\t')" read -r _d _f _o _src; do
        case "$_sdir" in
            abs)
                case "$_d" in "$ROOT"|"$ROOT"/*) ;; *) fail "shape $_shape: directory $_d is not under $ROOT" ;; esac
                _dabs="$_d" ;;
            canonical)
                case "$_d" in /*) ;; *) fail "shape $_shape: directory $_d is not absolute" ;; esac
                [ "$(real_dir "$_d")" = "$_d" ] || fail "shape $_shape: directory $_d is not canonical"
                _dabs="$_d" ;;
            reldb)
                case "$_d" in ../*) ;; *) fail "shape $_shape: directory $_d is not relative" ;; esac
                _dabs="$_db/$_d" ;;
        esac
        [ -d "$_dabs" ] || fail "shape $_shape: directory $_d does not exist"
        # The same folder the entry compiled in.
        read -r _want_dir <&3 || fail "shape $_shape: more entries than expected"
        [ "$(real_dir "$_dabs")" = "$_want_dir" ] || fail "shape $_shape: directory $_d is not where the entry compiled"
        # Under a symlinked folder (abs and reldb keep it as compiled).
        [ "$(real_dir "$_dabs")" = "$(cd "$_dabs" && pwd -L)" ] || _symlinked=$((_symlinked + 1))
        check_path "$_sfile" "$_f" "$_dabs"
        case "$_f" in /*) _fabs="$_f" ;; *) _fabs="$_dabs/$_f" ;; esac
        [ -f "$_fabs" ] || fail "shape $_shape: entry file does not resolve: $_fabs"
        [ "$(real_dir "$(dirname "$_fabs")")" = "$(dirname "$_fabs")" ] || _fsym=$((_fsym + 1))
        [ "$_src" = yes ] || fail "shape $_shape: $_f is not a word of the command"
        [ "$_o" = - ] || check_path "$_sfile" "$_o" "$_dabs"
    done <"$_db.entries" 3<"$_db.dirs"
    case "$_sdir" in
        canonical) ;;
        *) [ "$_symlinked" -gt 0 ] || fail "shape $_shape: no directory keeps the symlink" ;;
    esac
    case "$_sfile" in
        abs) [ "$_fsym" -gt 0 ] || fail "shape $_shape: no file keeps the symlink" ;;
        canonical) [ "$_fsym" -eq 0 ] || fail "shape $_shape: a file keeps a symlinked folder" ;;
    esac
    rm -f "$_db.entries" "$_db.dirs"
done <"$OUT/shapes.rows"

rm -f "$OUT/shapes.rows" "$OUT/entries.rows"
