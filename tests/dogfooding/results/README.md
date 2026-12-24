# Dogfooding run results (git-ignored)

This directory holds the output of dogfooding runs. Its contents are
git-ignored on purpose: only this README and the `.gitignore` are tracked, so
the directory stays visible in the source viewer while run artifacts never
land in `git status`.

Each run writes to its own subdirectory:

```
results/<target>/<label>/
  compile_commands.json   the CDB Bear captured this run
  build.log               stdout+stderr of the in-container build
  golden-diff.txt         human-readable golden comparison (on mismatch)
  golden-diff.json        machine-readable golden comparison (on mismatch)
  run-info                who and what made this run (see below)
```

`run-info` is written when the run finishes, whatever the outcome. It has
`key: value` lines: `bear_commit` (the commit Bear was built from),
`harness_dirty` (yes if `tests/dogfooding` differs from HEAD, untracked files
included), `date` (UTC), `target`, `label`, `mode`, `flags`, `outcome` and
`reason`. Bear is built from `git archive HEAD`, so the binary always equals
`bear_commit`. The file is removed when a run starts, so a run killed early or
failing before the run starts leaves none.

`suite/<label>/summary.txt` starts with the same identity (`bear_commit`,
`harness_dirty`, `date`, `label`, `slow`), then the table, then a final
`suite_outcome:` line. The release skill reads it.

`<label>` is supplied with `--label` (default `local`), so reruns under
different labels do not overwrite each other and can be compared after the
fact. The durable, reviewable goldens live separately under
`tests/dogfooding/goldens/` and ARE tracked.
