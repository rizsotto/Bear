---
name: release
description: Cut a release of Bear. Verify metadata, run the full check set, fast-forward to master, tag, and publish a GitHub release plus discussion announcement. Use when the user asks to release, cut a version, tag a release, or ship a new Bear version.
---

# Release Bear

This skill captures the release process. The goal is that running through it
mechanically produces a tagged, published release with consistent metadata.

Replace `X.Y.Z` with the version being released (e.g. `4.1.2`). The release
candidate branch is `next`; the release branch is `master`. Release
candidates and 4.3.x fix releases have their own sections near the end.

Pushing the tag and publishing the GitHub release are outward-facing and hard
to undo. Drive the steps below and confirm with the user before any
outward-facing action (the fast-forward to master, pushing the tag, creating
the release, posting the announcement).

## 1. Preconditions

- All work for the release is on `next`.
- Local `next` matches `origin/next`, so the CI result covers what gets
  merged:
  ```sh
  git checkout next
  git fetch origin
  git status                              # must be up to date with origin/next
  ```
  If you have local commits, push them first and wait for CI.
- `master` has no commits `next` is missing:
  ```sh
  git log --oneline next..origin/master   # must be empty
  ```
  `master` only moves by fast-forward from `next`, so a non-empty result
  means someone pushed to `master` directly. Stop and ask the user. Do not
  rebase or force-push a shared branch on your own. If the user agrees,
  rebase `next` onto `master` and force-push it; a merge commit would
  break `master`'s linear history:
  ```sh
  git rebase origin/master next
  git push --force-with-lease origin next
  ```
- Every workflow on the `origin/next` head commit is green: CI, security,
  docs site and platform CI. Each must be listed and `completed success`:
  ```sh
  gh run list --branch next --commit "$(git rev-parse origin/next)"
  ```
- Look at the FreeBSD CI (<https://jenkins.aokblast.me/job/bear/>, run
  by a FreeBSD contributor). It builds the `next` head every two hours, so
  it may lag a fresh push:
  ```sh
  curl -gs 'https://jenkins.aokblast.me/job/bear/lastBuild/api/json?tree=result,building,actions[lastBuiltRevision[SHA1]]'
  ```
  Tell the user the `result` and whether `SHA1` matches `origin/next`.
  It is not a blocker: a failure or a lagging build is for the user to
  weigh, not a reason to stop on your own.

## 2. Pre-flight checklist

Run the checks in root `CLAUDE.md` (Workflow step 6) from the repo root
on `next`. All must pass before tagging.

Run the test suite once more with no controlling terminal, the way a
distro build sandbox runs it: `setsid -w cargo test`. The terminal tests
must skip there, not fail.

Then check the dogfooding evidence. This is read only. The devcontainer
cannot run Podman, so never run `tests/dogfooding/` or `tests/consumer/`
from here. Read what the maintainer's host runs left in the shared tree:

```sh
git rev-parse --short HEAD                      # the release commit
grep -H '^date: ' tests/dogfooding/results/suite/*/summary.txt | sort -k2 | tail -n 1
ls tests/consumer/results/matrix-*.md           # newest, report only
```

The `grep` line names the newest suite summary (ISO UTC dates sort as text;
old summaries without a date drop out). Report its `bear_commit`,
`harness_dirty`, `date`, `slow` and `suite_outcome`. A missing
`suite_outcome` line means the suite was interrupted. Bear in a run is built
from `git archive HEAD`, so `bear_commit` names the binary; `harness_dirty`
says whether the harness differed from it. After a rebase `bear_commit` may
not be an ancestor, so compare trees, not history:

```sh
P='crates build-support Cargo.toml Cargo.lock scripts/install.sh tests/tools tests/dogfooding'
git diff --stat <bear_commit> HEAD -- $P       # non-empty: the evidence is stale
git log --oneline <bear_commit>..HEAD -- $P    # information only
```

The version-bump commit touches `Cargo.toml` and `Cargo.lock` as expected.
Ask the user to confirm the evidence, or to rerun `tests/dogfooding/suite.sh`
on the host, when there is no summary, `suite_outcome` is missing or not
`PASS`, `harness_dirty` is `yes`, or the diff is non-empty. For the consumer
matrix, report its date and commit line only. It is never a gate.

Then verify the release metadata:

| Item | Where | Check |
|---|---|---|
| Workspace version | `Cargo.toml` (`[workspace.package]`) | matches `X.Y.Z` |
| Lockfile in sync | `Cargo.lock` | `bear`, `compilers-codegen`, etc. show `X.Y.Z`; clean `cargo build` does not modify it |
| Man page date | `man/bear.1.md` line 3 | set to today (e.g. `April 25, 2026`) |
| Man page generated | `man/bear.1` | regenerated from `.md` (`man/CLAUDE.md`) |

If the workspace version does not match, commit
`chore(release): bump version to X.Y.Z` on `next` with the refreshed
`Cargo.lock`, push, and let CI run.

If the man page date or content changed, regenerate `bear.1` as
`man/CLAUDE.md` describes.

Commit any pre-flight fixups to `next`, push, let CI run again, and repeat
the workflow check from section 1 on the new head.

## 3. Merge to master

Use a fast-forward merge to keep `master`'s first-parent history linear, which
is the convention the 4.x series follows.

```sh
git checkout master
git pull --ff-only origin master
git merge --ff-only next
```

Do not create a merge commit. If `--ff-only` fails, `master` has commits
`next` lacks. Stop and ask the user, as in the preconditions. Do not
rebase or force-push `next` on your own.

## 4. Tag

Tags are unprefixed (`4.1.2`, not `v4.1.2`), annotated, and SSH-signed. The
message body uses the `v`-prefixed form.

Verify your signing config once:

```sh
git config --get gpg.format        # ssh
git config --get user.signingkey   # path or key starting with "key::"
git config --get tag.gpgsign       # true (recommended)
```

Then tag the merge tip:

```sh
git tag -s X.Y.Z -m "vX.Y.Z"
git tag --verify X.Y.Z             # confirm signature is good
```

## 5. Push

```sh
git push origin master
git push origin X.Y.Z
```

## 6. Draft release notes

Use prior releases as the template (`gh release view 4.1.1`). Sections, in
order, when applicable:

- `### Features`
- `### Bug Fixes`
- `### Performance`
- `### Internal Refactoring`
- `### Documentation`
- `### Closed Issues` - bullet list of `#NNN - one-line description`
- `### Thanks` - issue reporters and external PR authors, by `@handle`;
  plus the downstream packagers currently shipping Bear, by name or
  `@handle` where known (see the repology command below). Packagers are
  chronically invisible volunteers - name them every release.
- `### New Contributors` - first-time contributors only

Commit subjects are not enough on their own. A `refactor:` or `test:`
commit can still change something a user sees, typically the wording of a
diagnostic or the shape of a log line, and its subject will not say so.
Read the bodies, and read any rationale entry added since the previous
tag: those record accepted user-visible costs in their Consequences
section. Anything a user could have scripted against belongs in the notes
even when no feature changed.

Trailer:

```
**Full Changelog**: https://github.com/rizsotto/Bear/compare/PREV...X.Y.Z
```

Useful inputs while drafting:

```sh
# commit subjects since the previous tag
git log --pretty="%s" PREV..X.Y.Z

# rationale entries added since the previous tag; their Consequences
# sections name the user-visible deltas the subjects above will not
# (the first release after 4.3.1 also passes docs/rationale/, the old
# path, so the rename to specs/ is not listed as added)
git log --diff-filter=A --name-only --pretty=format: PREV..X.Y.Z -- specs/rationale/ \
    ':!specs/rationale/CLAUDE.md' ':!specs/rationale/TEMPLATE.md'

# external contributors since the previous tag
git log --pretty="%an <%ae>" PREV..X.Y.Z | sort -u

# issues closed since the previous tag
gh issue list --state closed --search "closed:>=YYYY-MM-DD" --limit 50

# PRs merged since the previous tag
gh pr list --state merged --search "merged:>=YYYY-MM-DD" --limit 50

# downstream packagers shipping the latest Bear (repology needs a User-Agent;
# "newest" entries are the repos that kept up with the previous release)
curl -s -A 'Bear-release-notes' 'https://repology.org/api/v1/project/bear-clang' |
    python3 -c "import json,sys; [print(p['repo'], p['version'], ', '.join(p.get('maintainers',[]))) for p in json.load(sys.stdin) if p.get('status')=='newest']"
```

Save the notes to a temporary file (e.g. `/tmp/release-notes.md`) - they are
reused for the GitHub release and the discussion announcement.

## 7. Publish the GitHub release

```sh
gh release create X.Y.Z \
    --title X.Y.Z \
    --notes-file /tmp/release-notes.md \
    --verify-tag
```

Use `--draft` first if you want to review the rendered output before it goes
live, then `gh release edit X.Y.Z --draft=false`.

## 8. Announce on the discussions thread

The pinned thread for release announcements is
<https://github.com/rizsotto/Bear/discussions/399>.

Keep the announcement short:

- One-line summary linking to the release page.
- Three to five highlight bullets.
- Thanks to issue reporters and external contributors by `@handle`.
- Invite users to open new issues for problems; the discussion thread is for
  general feedback.

Post with:

```sh
gh api graphql -f query='
  mutation($id: ID!, $body: String!) {
    addDiscussionComment(input: {discussionId: $id, body: $body}) {
      comment { url }
    }
  }' -f id=DISCUSSION_NODE_ID -f body="$(cat /tmp/announcement.md)"
```

(Get `DISCUSSION_NODE_ID` once via
`gh api graphql -f query='{ repository(owner:"rizsotto",name:"Bear") { discussion(number:399) { id } } }'`.)

Alternatively, paste through the web UI.

## 9. Post-release

- Pin the announcement comment in discussion #399 if you typically do.
- Verify the release page renders correctly and the tag signature is shown.
- Notify downstream packagers if the release contains packaging-relevant
  changes (install layout, prerequisites, breaking flags). Past channels:
  Homebrew, Arch, Debian/Fedora maintainers.

## Release candidate (5.0.0-rcN)

Use this path for `5.0.0-rc1`, `-rc2`, and so on. Steps 1 to 2 and 4 to 7
of the stable flow apply, with the differences below. Skip step 3 (merge
to master) and step 8 (announcement). `master` stays on 4.3.x until
5.0.0, because packagers follow it.

Replace `N` with the candidate number.

Preconditions:

- Local `next` matches `origin/next`. The RC tags the `next` head as it
  is. There is no RC branch.
- Every workflow on the `origin/next` head commit is green (step 1).
- The `master` check in step 1 is not needed. `master` is not touched.
- The workspace version in `Cargo.toml` is `5.0.0-rc.N` (with a dot).
  Check `Cargo.lock` is in sync. If not, commit
  `chore(release): bump version to 5.0.0-rc.N` on `next`, push, and let
  CI run.

Differences from the stable flow:

- The tag is `5.0.0-rcN` (no dot, no `v`), on the `next` head:
  ```sh
  git tag -s 5.0.0-rcN -m "v5.0.0-rcN"
  git tag --verify 5.0.0-rcN
  ```
- The tag name and the Cargo version differ (`5.0.0-rcN` vs
  `5.0.0-rc.N`), so `CARGO_PKG_VERSION` does not match the tag. The tag
  uses the 3.0.0-rc1 form. Cargo needs the dot to read it as a
  pre-release.
- Push only the tag. Do not push or fast-forward `master`:
  ```sh
  git push origin 5.0.0-rcN
  ```
- The release notes use the sections in step 6, plus a first paragraph
  that says:
  - this is a release candidate;
  - the `schema: 5` configuration file may still change before 5.0.0;
  - the migration guide from schema 4 to 5, linked at the tag, because
    the docs site deploys from `master` only and shows the 4.3 docs
    until 5.0.0:
    `https://github.com/rizsotto/Bear/blob/5.0.0-rcN/site/src/guides/migrate-to-schema-5.md`

  Check the link opens before you publish. The path comes from the
  `MIGRATION_GUIDE` URL in `crates/bear/src/config/loader.rs`
  (`.../guides/migrate-to-schema-5.html`).
- Mark it as a pre-release:
  ```sh
  gh release create 5.0.0-rcN \
      --title 5.0.0-rcN \
      --notes-file /tmp/release-notes.md \
      --prerelease \
      --verify-tag
  ```
  Do not pass `--latest`. The Latest release stays on 4.3.x.
- Compare against the previous tag in the changelog trailer (the last
  RC, or the last 4.3.x tag for `rc1`).
- No announcement in discussion #399 unless the user asks. Do not notify
  packagers. A candidate is not for packaging.

Ask the user before pushing the tag and before creating the release.

## 4.3.x fix release

Use this path for a fix to the 4.3 series while `master` is on 4.3.x and
`next` carries 5.0 work. Replace `4.3.M` with the new version.

Allowed only for: a security issue, a build failure on a current
compiler, OS or toolchain, a crash, or wrong or missing entries that 4.3
introduced. Everything else waits for 5.0. If the fix does not fit, stop
and ask the user.

Preconditions:

- The fix is already on `next`, merged and green. `next` is never
  rewritten for a fix release.
- Find the last 4.3.x tag (`git tag --list '4.3.*' --sort=-v:refname`).
  Cut or reuse `fix/4.3.x` from it:
  ```sh
  git checkout -b fix/4.3.x PREV      # first time only
  git checkout fix/4.3.x              # later fixes
  ```
- Cherry-pick the fix commits with `-x`, so the origin is recorded:
  ```sh
  git cherry-pick -x COMMIT...
  ```
  Resolve conflicts by hand. The code differs from `next`, so re-run
  the checks, do not trust the pick.
- Run the pre-flight checks (step 2) on `fix/4.3.x`. The workspace
  version must be `4.3.M`. Bump it with
  `chore(release): bump version to 4.3.M` and a refreshed `Cargo.lock`
  if needed. Set the man page date to today.
- Push `fix/4.3.x` and wait for CI. Every workflow on its head commit
  must be `completed success`:
  ```sh
  gh run list --branch fix/4.3.x --commit "$(git rev-parse origin/fix/4.3.x)"
  ```

Differences from the stable flow:

- Skip step 3. `master` does not move and `next` is not touched.
- Tag the `fix/4.3.x` head, not `master`:
  ```sh
  git tag -s 4.3.M -m "v4.3.M"
  git tag --verify 4.3.M
  git push origin 4.3.M
  ```
- Release notes list only the fix and its closed issues. Compare against
  the previous 4.3.x tag.
- Publish as the Latest release, since `master` users follow 4.3.x:
  ```sh
  gh release create 4.3.M \
      --title 4.3.M \
      --notes-file /tmp/release-notes.md \
      --latest \
      --verify-tag
  ```
- Announce in discussion #399 (step 8) and notify packagers (step 9).
  A fix release is what packagers want, especially a security fix.

Ask the user before pushing the branch, pushing the tag, creating the
release, and posting the announcement.

## Conventions reference

| Item | Convention |
|---|---|
| Release candidate branch | `next` |
| Release branch | `master` |
| Tag name | `X.Y.Z` (no `v` prefix) |
| Tag type | annotated, SSH-signed |
| Tag message | `vX.Y.Z` |
| GitHub release title | `X.Y.Z` |
| Merge style | fast-forward only |
| Version source of truth | `Cargo.toml` `[workspace.package].version` |
| RC tag / Cargo version | `5.0.0-rcN` / `5.0.0-rc.N` |
| RC release | `--prerelease`, tagged on `next`, `master` not moved |
| 4.3.x fix release | tagged on `fix/4.3.x`, `--latest`, `master` not moved |
