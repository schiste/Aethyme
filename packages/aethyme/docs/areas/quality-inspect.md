# Area notes: quality inspection

Last Updated: 2026-12-24

## What `quality inspect` reads

`quality inspect` checks a copy of the tracked files as they are in the working
tree, without vendored or generated ones; a clean report is not a passing gate.

Area: `aethyme-quality/src/snapshot*`, `engine/inspect.rs`, `quality_cli*`.

- Uncommitted edits to tracked files are included; untracked files are not.
- Files are dropped as generated unless `--include-generated` is passed: by
  name, by `linguist-generated`, or because text such as `do not edit` appears
  anywhere in their first 64 KiB.
- A detector with no inputs is recorded as skipped. An unknown `--detectors`
  name is ignored.
- Findings are advisory: a report with findings still exits 0.

Proof: tests in `snapshot.rs`, for example
`materializes_only_tracked_relevant_regular_files`; in `engine.rs`,
`tracked_inspection_ignores_untracked_irrelevant_ui_files`. Neither asserts that
uncommitted edits are read.
Detail: module comment of `lib.rs`.

## Detector path rules

Today detectors skip any file whose absolute path has a dot-named directory, so
`ai-ready` on a checkout below one reads no source; only a note about missing
permission files can remain.

Area: `aethyme-quality/src/walk*` and `detectors/`.

- The same absolute-path rule skips `build`, `dist`, `node_modules`, `venv` and
  the other excluded names, including in parent directories of the repository.
- `quality inspect` runs detectors on a copy in the system temporary directory,
  so the rule judges that directory's path plus each file's path inside the
  repository, not where your checkout is.
- The ability-coverage search for permission files has no skip rules.
- The crate is frozen: it takes fixes, not features.

Proof: `walk.rs`, `skip_rules_match_python` (the rule); `detectors/mod.rs`,
`detectors_skip_undecodable_empty_and_excluded_files` (no finding comes from
`node_modules`).
Detail: comment on `should_skip_file` in `walk/skip.rs`.
