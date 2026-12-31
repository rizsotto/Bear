#!/usr/bin/env python3
# Generate site/src/reference/configuration.md from the CONFIGURATION section
# of man/bear.1.md, which is the source. Only the block between the markers
# is replaced. An optional argument overrides the output path.
#
#     python3 scripts/generate-configuration-reference.py [output]
#
# Exit codes: 0 generated; 1 a shape in the man page that this script does not
# know, or no markers on the page; 2 the man page or the page is missing.

import re
import sys
from pathlib import Path

BEGIN_MARKER = (
    "<!-- BEGIN GENERATED: scripts/generate-configuration-reference.py -- "
    "DO NOT EDIT. Edits inside this block are lost the next time the "
    "script runs. -->"
)
END_MARKER = "<!-- END GENERATED -->"

SECTION = "# CONFIGURATION"
HEADING = re.compile(r"## (.+)")
BULLET = re.compile(r"( {0}| {2})- (?! )")
# "**a**, **b.c**:" at the start of a top level bullet names keys.
KEY_ITEM = re.compile(r"- (\*\*[a-z_.]+\*\*(?:, \*\*[a-z_.]+\*\*)*):")
# Headings, numbered lists, misplaced bullets, tables, quotes, definition lists.
UNKNOWN = re.compile(r"(#|\d+\. |[-*+] |[-=]+$|[|>]|: |~~~|```)")
LONG_OPTION = re.compile(r"(?:\\-){2}[a-z]+(?:\\?-[a-z]+)*")


def section_lines(text: str) -> list[str]:
    lines = text.splitlines()
    if SECTION not in lines:
        raise ValueError(f"no '{SECTION}' heading")
    body: list[str] = []
    fenced = False
    for line in lines[lines.index(SECTION) + 1 :]:
        if not fenced and line.startswith("# "):
            return body
        if line.startswith("```"):
            fenced = not fenced
        body.append(line)
    raise ValueError(f"no heading closes '{SECTION}'")


def full_keys(section: str | None, item: str) -> str:
    """Turn '- **dir**: ...' under '## intercept' into '- **`intercept.dir`**: ...'."""
    match = KEY_ITEM.match(item)
    if not match or not section or not re.fullmatch(r"[a-z_]+", section):
        raise ValueError(f"not a key bullet: {item!r} under '## {section}'")
    names = re.findall(r"[a-z_.]+", match[1])
    keys = ", ".join(f"**`{section}.{name}`**" for name in names)
    return f"- {keys}{item[match.end(1):]}"


def convert(lines: list[str]) -> list[str]:
    out: list[str] = []
    section = None
    fenced = False
    blank = True
    indent = 0  # the column where the text of the current paragraph starts
    for line in lines:
        if fenced or line.startswith("```"):
            fenced ^= line.startswith("```")
            out.append(line)
            blank, indent = False, 0
            continue
        if not line:
            out.append(line)
            blank = True
            continue

        text = line.lstrip(" ")
        spaces = len(line) - len(text)
        if heading := HEADING.fullmatch(line):
            section, indent = heading[1], 0
        elif BULLET.match(line):
            indent = spaces + 2
            if spaces == 0 and text.startswith("- **"):
                text = full_keys(section, text)
        elif spaces > indent or UNKNOWN.match(text):
            raise ValueError(f"unknown shape: {line!r}")
        else:
            # A new paragraph keeps its own indent. A wrapped line gets the
            # indent of the paragraph it continues.
            indent = spaces if blank else indent
            spaces = indent
        text = LONG_OPTION.sub(lambda m: "`" + m[0].replace("\\", "") + "`", text)
        if "\\" in text:
            raise ValueError(f"unknown escape: {line!r}")
        out.append(" " * spaces + text)
        blank = False
    return out


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    man_path = repo_root / "man" / "bear.1.md"
    template_path = repo_root / "site" / "src" / "reference" / "configuration.md"

    for path in (man_path, template_path):
        if not path.is_file():
            print(f"error: no file at {path}", file=sys.stderr)
            return 2

    output_path = Path(sys.argv[1]) if len(sys.argv) > 1 else template_path

    try:
        generated = "\n".join(convert(section_lines(man_path.read_text()))).strip("\n")
    except ValueError as exc:
        print(f"error: {man_path}: {exc}", file=sys.stderr)
        return 1

    text = template_path.read_text()
    begin_idx = text.find(BEGIN_MARKER)
    end_idx = text.find(END_MARKER)
    if begin_idx < 0 or end_idx < begin_idx:
        print(f"error: {template_path} has no generated block markers", file=sys.stderr)
        return 1

    output_path.write_text(
        text[: begin_idx + len(BEGIN_MARKER)]
        + "\n\n"
        + generated
        + "\n\n"
        + text[end_idx:]
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
