---
name: requirements
description: Write, modify, or audit requirement files under specs/requirements. Pick the single owning file, keep the text contract-only, name IDs so they need no explanation, check for conflicts with other contracts and rejected options, and verify cross-references and test coverage. Use when the user asks to add, change, audit, or review a requirement, or when the workflow calls for writing one.
---

# Write and maintain requirement files

The rules are in `specs/requirements/CLAUDE.md`; read it first. A new file
fills `specs/requirements/TEMPLATE.md`. This skill is the method.

The checks are named rules below. Each action then lists which rules it
applies and in what order. Pick the action first:

- [Write or change a contract](#write-or-change-a-contract): a new
  requirement, or an edit that changes what the user can expect.
- [Maintenance edit](#maintenance-edit): a wording-only edit that
  changes no outcome.
- [Audit](#audit): a review of the whole directory.

## Rules

### Single owner

Every behavior has exactly one owning requirement file. Before adding
any passage, find where it belongs:

- `ls specs/requirements/` and grep the directory for the key nouns of
  the behavior. Read every file that hits.
- An owner exists: extend it. No owner: create a new file.
- The new content is one instance of a contract other files also
  instantiate (another recognized toolchain, another output filter):
  extend the shared owner, usually with a table row. Do not create a
  per-instance file. A new file that would restate an existing contract
  with the names changed is a signal to merge, not to add.
- Two files each state half of one contract (one says "exits non-zero
  when X", another says "X never affects the exit code"): that is a
  latent contradiction. Pick or create one owner, state the full
  contract there organized around the principle that resolves the
  halves, and reduce the other files to one-line deferrals. Propose
  this in the decision log first ([Conflicts](#conflicts)).

When another file needs to mention the behavior, it gets a one-line
pointer naming the owner ("owned by `output-duplicate-detection`"),
never a re-narration. If a re-narration can drift, it will.

### ID naming

- Take the prefix from the existing filenames. Do not invent a new
  prefix for one file. Pick the prefix by what the content is about,
  not by which crate implements it.
- Place the new ID next to the most similar existing ID. If a reader
  needs prose to tell them apart, rename until the names alone carry
  the distinction. Disambiguation paragraphs are a naming bug.
- Renaming or merging an ID is one atomic change: update every
  `Requirements:` tag in tests (the lookup grep is in
  `tests/integration/CLAUDE.md`) and every cross-reference in `specs/`.

### Contract-only body

For every sentence ask: is this what the user can expect (keep), why we
chose it (rationale entry), or how it is built (code comment)? Beyond
the list in `specs/requirements/CLAUDE.md`, strike:

- Rust API and type names standing in for behavior
  (`Path::canonicalize`, crate names, function names). State the
  observable behavior instead.
- Internal file names as actors in acceptance criteria (a YAML
  interpreter definition, a module path).
- Buffering or performance speculation dressed as a constraint.
- History: what the code used to do, fixed-bug narratives, unimplemented
  proposals, config keys that never shipped. A regression scenario that
  cites an issue number is contract, not history, and stays.
- Contracts phrased as a diff against the past ("same as before this
  feature"). State the behavior absolutely. An Intent that describes
  the pre-fix bug in present tense turns false once the fix ships.
- Copies of external specifications. Link them.

### Cross-references

A link is two claims: the target exists, and the gloss describes it.
The references script ([Verify](#verify)) checks the first. For the
second, read the target and confirm the sentence around the link
matches what that file owns. A gloss describing env-derived flags that
links the wrapper mechanism is worse than no link.

### Conflicts

[Single owner](#single-owner) finds where a behavior belongs. This rule
checks a contract against everything it could contradict.

- For each acceptance criterion, ask: does another file state an
  outcome for the same input or condition? If so, can both be true at
  once? If not, that is a conflict.
- Grep `specs/rationale/` and the rejected requirement files
  (`grep -l '^status: rejected' specs/requirements/*.md`) for the key
  nouns. A contract that brings back a rejected option is a conflict
  too.
- List what you found in the decision log. For each overlap or
  conflict, name the files involved and how it is resolved. If there
  are none, write "no conflicts found" and list the files you read. In
  an audit, the list goes in the report.

Each conflict is resolved one of three ways:

- Defer: the overlap is already owned elsewhere. Drop it from the new
  text and point to the owner.
- Merge: two files hold halves of one contract. Apply the split-contract
  method in [Single owner](#single-owner).
- Ask: the outcomes really differ. Say which one you would keep and
  why, and let the user decide.

A conflict is never resolved silently. A fix that changes another
contract goes in the decision log for approval before you edit that
file. Its status follows `specs/requirements/CLAUDE.md`.

## Actions

### Write or change a contract

1. Find the owner ([Single owner](#single-owner)). A new file gets its
   ID from [ID naming](#id-naming).
2. Draft the text under [Contract-only body](#contract-only-body) and
   [Cross-references](#cross-references).
3. Before presenting the draft, read every file with the same area
   prefix in full, plus every file that hit the owner grep. Do not skim
   the titles. Apply [Conflicts](#conflicts) to the draft.
4. Run [Verify](#verify).

### Maintenance edit

Apply the rules to the passages the change touches.
[Conflicts](#conflicts) does not apply, since no outcome changes. A
merge, a split-contract fix, or any move of ownership is not a
maintenance edit; it goes through
[Write or change a contract](#write-or-change-a-contract).

Fix genre violations you are already rewriting; note violations
elsewhere in the file and propose a separate cleanup rather than
growing the change. A deliberate directory-wide sweep is its own task
with its own commit series. Then run [Verify](#verify).

### Audit

An audit is its own task. It reports findings first and fixes them
later. It works best when run by an agent that did not write the files
under audit.

1. Run the scripts in [Verify](#verify) and record their output.
2. Read each file against [ID naming](#id-naming),
   [Contract-only body](#contract-only-body), and
   [Cross-references](#cross-references).
3. For each area prefix, read all its files together and apply
   [Conflicts](#conflicts) across them. Look for split contracts too
   ([Single owner](#single-owner)).
4. Across areas, grep each file's key nouns in the other areas and
   apply [Conflicts](#conflicts) to every hit. Also grep for outcomes
   many files touch under different nouns: the exit code, what is
   written to the output, and diagnostics.
5. Report the findings, grouped by file, most serious first. A fix that
   changes a contract goes through
   [Write or change a contract](#write-or-change-a-contract). Any
   other fix is a [Maintenance edit](#maintenance-edit).

## Verify

```sh
./scripts/check-requirements-coverage.sh
./scripts/check-requirements-references.sh
```

Both must exit 0. The `REVIEW` lines are prompts, not verdicts. A hit in
Intent or acceptance criteria almost always needs a fix.

After writing or editing, read the touched file once more against the
rules and `TEMPLATE.md`.
