# Assemblers are a YAML kind

## Context

An assembler (nasm, yasm, fasm) only assembles. It never links. Bear
derived steps as if every program could link, so `nasm -f elf64 -o a.o
a.asm` got a link step next to its compile step. The compile entry was
right, but the call shape was wrong.

The family YAML needs to say this. The `type:` field is already a closed
kind enum (`compiler`, `launcher`), so there are two natural places.

Options considered:

- A `passes:` list per family. It repeats the same fact in every
  assembler file. It also cannot express an archiver: `ar` has no
  preprocessing, compiling, or assembling at all, and its inputs are
  members, not sources.
- A `last_pass:` value per family. It is smaller, but it has the same
  flaw. It is a knob on a compiler-shaped model, and an archiver does not
  fit that model.
- A third kind, `type: assembler`. It matches the closed `type:` enum, and
  it is how people think of these programs. Linker and archiver kinds are
  coming. Each kind needs its own rule for how steps are derived, and a
  kind is the place to hang a rule. A pass list is not.

## Decision

Assemblers are their own YAML kind, `type: assembler`, with the compiler
schema. The kind reaches the interpretation through the tool, and an
assembler's last pass is assembling. Flags such as nasm's `-E` can still
stop earlier.

## Consequences

An assembler call gets compile steps and no link step. Compile entries do
not change. A new kind (linker, archiver) adds a variant and a rule for
its steps, and no YAML key.

## References

- [output-compilation-entries](../requirements/output-compilation-entries.md), the requirement this supports
- [compiler-passes-per-input](compiler-passes-per-input.md), how passes are worked out
- [compiler-family-definition](compiler-family-definition.md), the family YAML
